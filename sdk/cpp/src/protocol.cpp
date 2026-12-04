#include "internal.hpp"
#include <algorithm>
#include <atomic>
#include <cstdio>
#include <limits>
using namespace si104_impl;
namespace {
thread_local si104_error_info error{};
template <class F> int guard(F f) noexcept {
    error = {};
    try {
        f();
        return SI104_OK;
    } catch (const Failure &e) {
        error.code = e.code;
        error.backend_code = e.backend;
        error.firmware_status = e.firmware;
        error.completion_unknown = e.unknown;
        std::snprintf(error.message, sizeof(error.message), "%s", e.what());
        return e.code;
    } catch (const std::exception &e) {
        error.code = SI104_IO;
        std::snprintf(error.message, sizeof(error.message), "%s", e.what());
        return error.code;
    } catch (...) {
        error.code = SI104_IO;
        std::snprintf(error.message, sizeof(error.message), "unknown SDK failure");
        return error.code;
    }
}
Client &client(si104_device *d) {
    require(d, "device is closed/null");
    return d->client;
}
void buffer(const void *p, uint32_t n) { require(p || !n, "null buffer with nonzero length"); }
void channel(uint32_t ch) { require(ch < 4, "I2C channel must be 0..3"); }
// Conservatively classify extension commands too: a lost reply must never
// encourage an application to replay a write or a consuming read.
bool has_effect(uint32_t interface, uint8_t cmd) {
    return !((cmd >= 1 && cmd <= 7) || (interface == 4 && cmd == 0x26) ||
             (interface < 4 && cmd == 0x19));
}
Bytes bytes(const uint8_t *p, uint32_t n) {
    buffer(p, n);
    Bytes b;
    append(b, p, n);
    return b;
}
} // namespace
Client::Client(std::unique_ptr<Transport> t, uint32_t m, uint32_t ms)
    : transport(std::move(t)), mask(m), timeout(ms) {
    static std::atomic<uint32_t> generation{0x104};
    auto seed = uint32_t(std::chrono::steady_clock::now().time_since_epoch().count()) +
                generation.fetch_add(0x101);
    for (unsigned i = 0; i < sequence.size(); ++i)
        sequence[i] = uint16_t(seed + i * 0x1f11U);
}
Bytes Client::request(uint32_t i, uint8_t cmd, const Bytes &p) {
    std::lock_guard<std::recursive_mutex> lock(mutex);
    require(i < 5 && (mask & (1U << i)), "interface was not opened");
    require(p.size() <= 512, "payload exceeds 512 bytes");
    if (++sequence[i] == 0)
        ++sequence[i];
    const auto seq = sequence[i];
    Bytes frame;
    put16(frame, 0xa55a);
    frame.insert(frame.end(), {1, cmd, uint8_t(i == 4 ? 0 : i), 0});
    put16(frame, seq);
    put16(frame, uint32_t(p.size()));
    put16(frame, 0);
    frame.insert(frame.end(), p.begin(), p.end());
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout);
    auto remaining = [&]() {
        auto n = std::chrono::duration_cast<std::chrono::milliseconds>(
                     deadline - std::chrono::steady_clock::now())
                     .count();
        if (n <= 0)
            throw Failure(SI104_TIMEOUT, "USB request deadline expired");
        return unsigned(n);
    };
    try {
        transport->write(i, frame, remaining());
        auto mps = transport->max_packet(i);
        if (mps && frame.size() % mps == 0)
            transport->write(i, {}, remaining());
        unsigned stale = 0, zlps = 0;
        for (;;) {
            auto r = transport->read(i, remaining());
            if (r.empty()) {
                if (++zlps > 8)
                    throw Failure(SI104_PROTOCOL, "too many empty USB replies");
                continue;
            }
            if (r.size() < 12 || u16(r.data()) != 0xa55a || r[2] != 1 || r[4] != (i == 4 ? 0 : i) ||
                r[5])
                throw Failure(SI104_PROTOCOL, "invalid reply header/channel");
            const auto len = u16(r.data() + 8);
            if (len > 512 || r.size() != 12U + len)
                throw Failure(SI104_PROTOCOL, "invalid reply length");
            if (u16(r.data() + 6) != seq) {
                if (++stale > 8)
                    throw Failure(SI104_PROTOCOL, "too many stale USB replies");
                continue;
            }
            if (r[3] != cmd)
                throw Failure(SI104_PROTOCOL, "reply command mismatch");
            auto status = u16(r.data() + 10);
            if (status) {
                int code = status == 8    ? SI104_TIMEOUT
                           : status == 10 ? SI104_BUSY
                           : status == 9  ? SI104_UNSUPPORTED
                                          : SI104_FIRMWARE;
                throw Failure(code,
                              "device rejected command (status=" + std::to_string(status) + ")", 0,
                              status, has_effect(i, cmd) && (status == 7 || status == 8));
            }
            return Bytes(r.begin() + 12, r.end());
        }
    } catch (Failure &e) {
        if (!e.firmware && has_effect(i, cmd))
            e.unknown = true;
        throw;
    }
}
void Client::configure_spi(const si104_spi_config &c) {
    require(c.data_bits >= 1 && c.data_bits <= 32, "SPI data_bits must be 1..32");
    require(c.sclk_hz >= 50000 && c.sclk_hz <= 40000000, "SPI SCLK must be 50000..40000000 Hz");
    require(c.timeout_ms >= 1 && c.timeout_ms <= 60000, "SPI timeout must be 1..60000 ms");
    require(c.role <= 1 && c.cpol <= 1 && c.cpha <= 1 && c.lsb_first <= 1 && c.io_mode <= 2 &&
                c.prefer_dma <= 1 && c.cs_active_high <= 1 && !c.reserved,
            "invalid SPI flags");
    require(!c.role || (!c.io_mode && !c.cs_active_high),
            "SPI slave requires single I/O and active-low CS");
    if (c.cs_active_high) {
        auto v = request(4, 2, {});
        exact(v, 4);
        if (!(v[2] & 2))
            throw Failure(SI104_UNSUPPORTED, "device lacks CS polarity selection");
    }
    Bytes p = {c.role,
               c.cpol,
               c.cpha,
               c.lsb_first,
               uint8_t(c.data_bits),
               c.io_mode,
               uint8_t(c.prefer_dma | (c.cs_active_high << 1)),
               0};
    put32(p, c.sclk_hz);
    put16(p, c.timeout_ms);
    put16(p, 0);
    exact(request(4, 0x20, p), 0);
}
void Client::staged(const uint8_t *tx, uint32_t n, uint32_t flags) {
    auto v = request(4, 2, {});
    exact(v, 4);
    if (!(v[2] & 1))
        throw Failure(SI104_UNSUPPORTED, "device lacks staged SPI TX");
    Bytes p;
    put16(p, n);
    put16(p, 0);
    put16(p, flags);
    put16(p, 0);
    try {
        exact(request(4, 0x23, p), 0);
    } catch (const Failure &e) {
        if (!e.firmware) {
            try {
                request(4, 0x22, {});
            } catch (...) {
            }
        }
        throw;
    }
    const auto begin_sequence = sequence[4];
    try {
        for (uint32_t offset = 0; offset < n;) {
            auto count = std::min(508U, n - offset);
            p.clear();
            put16(p, offset);
            put16(p, count);
            append(p, tx + offset, count);
            exact(request(4, 0x24, p), 0);
            offset += count;
        }
        try {
            exact(request(4, 0x25, {}), 0);
            return;
        } catch (Failure &failure) {
            if (!failure.firmware)
                failure.unknown = true;
            const auto commit_sequence = sequence[4];
            // Resolve a lost reply only with this COMMIT's completed success record.
            if (!failure.firmware && v[0] == 1 && v[1] >= 3) {
                try {
                    auto status = request(4, 0x26, {});
                    if (status.size() == 16 && status[0] == 3 && u16(status.data() + 2) == n &&
                        u16(status.data() + 4) == n && u16(status.data() + 6) == begin_sequence &&
                        u16(status.data() + 8) == commit_sequence && u16(status.data() + 10) == 0)
                        return;
                } catch (...) {
                }
            }
            throw;
        }
    } catch (...) {
        try {
            request(4, 0x22, {});
        } catch (...) {
        }
        throw;
    }
}
void Client::spi(const uint8_t *tx, uint32_t nt, uint8_t *rx, uint32_t nr, uint32_t flags) {
    buffer(tx, nt);
    buffer(rx, nr);
    require(nt || nr, "empty SPI transfer");
    require(nt <= 4096 && nr <= 512 && flags <= 3, "SPI transfer exceeds limits/flags");
    require(nt <= 504 || !nr, "long SPI TX supports TX-only");
    auto status = request(4, 3, {});
    exact(status, 24);
    auto bits = status[4];
    require(bits >= 1 && bits <= 32, "invalid configured SPI width");
    const auto stride = (bits + 7U) / 8U;
    require(nt % stride == 0 && nr % stride == 0, "SPI data must contain complete words");
    if (nt > 504) {
        require(!status[0] && !status[5] && (bits == 8 || bits == 16 || bits == 32) &&
                    nt / stride <= 1024,
                "long SPI TX requires master single-I/O, 8/16/32 bits and <=1024 words");
        staged(tx, nt, flags);
        return;
    }
    Bytes p;
    put16(p, nt);
    put16(p, nr);
    put16(p, flags);
    put16(p, 0);
    append(p, tx, nt);
    auto r = request(4, 0x21, p);
    if (r.size() != nr)
        throw Failure(SI104_PROTOCOL, "SPI result length mismatch; IO already requested", 0, 0,
                      true);
    if (nr)
        std::memcpy(rx, r.data(), nr);
}
void Client::words(const uint32_t *words, uint32_t n, uint32_t flags) {
    require(words && n && n <= 1024, "SPI words must contain 1..1024 values");
    require(flags <= 3, "unsupported SPI flags");
    auto status = request(4, 3, {});
    exact(status, 24);
    auto bits = status[4];
    require(!status[0] && !status[5] && (bits == 8 || bits == 16 || bits == 32),
            "tx_words requires master single-I/O and 8/16/32 bits");
    Bytes data;
    data.reserve(n * (bits / 8));
    for (uint32_t i = 0; i < n; ++i) {
        require(bits == 32 || words[i] < (1U << bits), "word exceeds configured SPI width");
        for (unsigned j = 0; j < unsigned(bits) / 8; ++j)
            data.push_back(uint8_t(words[i] >> (j * 8)));
    }
    spi(data.data(), uint32_t(data.size()), nullptr, 0, flags);
}
extern "C" {
uint32_t si104_abi_version(void) { return 0x00010000; }
const si104_error_info *si104_last_error(void) { return &error; }
int si104_enumerate(si104_usb_info *items, size_t capacity, size_t *count) {
    return guard([&] {
        require(count && (!capacity || items), "invalid enumeration buffer");
        auto devices = enumerate_usb();
        *count = devices.size();
        std::copy_n(devices.begin(), std::min(capacity, devices.size()), items);
        if (capacity < devices.size())
            throw Failure(SI104_BUFFER, "enumeration buffer too small");
    });
}
int si104_open(const char *serial, uint32_t mask, uint32_t timeout, si104_device **out) {
    return guard([&] {
        require(out, "null output handle");
        *out = nullptr;
        require(mask && !(mask & ~31U), "interface mask must select bits 0..4");
        require(timeout && timeout <= 120000, "USB timeout must be 1..120000 ms");
        auto transport = open_usb(serial, mask);
        auto d = std::make_unique<si104_device>(std::move(transport), mask, timeout);
        *out = d.release();
    });
}
void si104_close(si104_device *d) { delete d; }
int si104_set_usb_timeout(si104_device *d, uint32_t ms) {
    return guard([&] {
        auto &c = client(d);
        std::lock_guard<std::recursive_mutex> lock(c.mutex);
        require(ms && ms <= 120000, "USB timeout must be 1..120000 ms");
        c.timeout = ms;
    });
}
int si104_request(si104_device *d, uint32_t i, uint8_t cmd, const uint8_t *p, uint32_t n,
                  uint8_t *r, uint32_t *nr) {
    return guard([&] {
        require(n <= 512 && nr, "invalid request size");
        buffer(r, *nr);
        auto result = client(d).request(i, cmd, bytes(p, n));
        auto capacity = *nr;
        *nr = uint32_t(result.size());
        if (capacity < result.size())
            throw Failure(SI104_BUFFER, "reply buffer too small; command already executed", 0, 0,
                          has_effect(i, cmd));
        if (!result.empty())
            std::memcpy(r, result.data(), result.size());
    });
}
int si104_get_info(si104_device *d, uint32_t i, si104_info *info) {
    return guard([&] {
        require(info, "null info output");
        auto r = client(d).request(i, 5, {});
        exact(r, 64);
        require(std::find(r.begin() + 24, r.end(), 0) != r.end(), "unterminated device serial");
        info->model = u32(r.data());
        info->firmware_version = u32(r.data() + 4);
        std::memcpy(info->uuid, r.data() + 8, 16);
        std::memcpy(info->serial, r.data() + 24, 40);
    });
}
int si104_spi_configure(si104_device *d, const si104_spi_config *config) {
    return guard([&] {
        require(config, "null SPI config");
        auto &c = client(d);
        std::lock_guard<std::recursive_mutex> lock(c.mutex);
        c.configure_spi(*config);
    });
}
int si104_spi_transfer(si104_device *d, const uint8_t *tx, uint32_t nt, uint8_t *rx, uint32_t nr,
                       uint32_t flags) {
    return guard([&] {
        auto &c = client(d);
        std::lock_guard<std::recursive_mutex> lock(c.mutex);
        c.spi(tx, nt, rx, nr, flags);
    });
}
int si104_spi_tx_words(si104_device *d, const uint32_t *w, uint32_t n, uint32_t flags) {
    return guard([&] {
        auto &c = client(d);
        std::lock_guard<std::recursive_mutex> lock(c.mutex);
        c.words(w, n, flags);
    });
}
int si104_i2c_configure(si104_device *d, uint32_t ch, const si104_i2c_config *c) {
    return guard([&] {
        channel(ch);
        require(c, "null I2C config");
        require(c->role <= 1 && c->mode <= 3 && c->addr_10bit <= 1 && c->slave_mode <= 2 &&
                    c->reg_addr_16bit <= 1 && c->data_16bit <= 1 && c->data_big_endian <= 1 &&
                    !c->reserved,
                "invalid I2C flags");
        require(c->bus_hz <= 1000000 && (c->mode != 3 || c->bus_hz >= 10000) &&
                    c->timeout_ms <= 60000 && c->slave_addr <= (c->addr_10bit ? 1023 : 127),
                "invalid I2C rate/address/timeout");
        Bytes p = {c->role, c->mode, c->addr_10bit,
                   uint8_t(c->slave_mode | (c->reg_addr_16bit << 2) | (c->data_16bit << 3) |
                           (c->data_big_endian << 4))};
        put32(p, c->bus_hz);
        put16(p, c->slave_addr);
        put16(p, c->timeout_ms);
        exact(client(d).request(ch, 0x10, p), 0);
    });
}
int si104_i2c_transfer(si104_device *d, uint32_t ch, uint32_t addr, const uint8_t *tx, uint32_t nt,
                       uint8_t *rx, uint32_t nr, uint32_t monitor, si104_vcc_info *vcc) {
    return guard([&] {
        channel(ch);
        buffer(tx, nt);
        buffer(rx, nr);
        require(addr <= 1023 && nt <= 504 && nr <= (monitor ? 506U : 512U) && monitor <= 1 &&
                    (nt || nr),
                "invalid I2C transfer size/address/monitor");
        Bytes p;
        put16(p, addr);
        put16(p, monitor ? 0x8000 : 0);
        put16(p, nt);
        put16(p, nr);
        append(p, tx, nt);
        auto r = client(d).request(ch, 0x11, p);
        if (vcc)
            *vcc = {};
        if (monitor && r.size() == nr + 6) {
            if (vcc)
                *vcc = {u16(r.data() + nr), u16(r.data() + nr + 2), r[nr + 4], r[nr + 5]};
        } else if (monitor || r.size() != nr)
            throw Failure(SI104_PROTOCOL, "I2C result length mismatch; IO already requested", 0, 0,
                          true);
        if (nr)
            std::memcpy(rx, r.data(), nr);
    });
}
int si104_i2c_read_buffer(si104_device *d, uint32_t ch, uint8_t cmd, uint32_t offset, uint8_t *data,
                          uint32_t *size) {
    return guard([&] {
        channel(ch);
        require(size && offset <= 65535, "invalid I2C buffer range");
        auto n = *size;
        buffer(data, n);
        require(n <= (cmd == 0x1a ? 256U : 512U) &&
                    (cmd == 0x12 || cmd == 0x17 || cmd == 0x19 || cmd == 0x1a),
                "invalid I2C read command/length");
        require((cmd != 0x19 && cmd != 0x1a) || offset + n <= 65536, "I2C range wraps");
        Bytes p;
        if (cmd == 0x19 || cmd == 0x1a)
            put16(p, offset);
        put16(p, n);
        auto r = client(d).request(ch, cmd, p);
        if (r.size() > n)
            throw Failure(SI104_PROTOCOL, "I2C response exceeds requested size", 0, 0,
                          has_effect(ch, cmd));
        if (cmd == 0x19)
            exact(r, n);
        if (!r.empty())
            std::memcpy(data, r.data(), r.size());
        *size = uint32_t(r.size());
    });
}
int si104_i2c_write_buffer(si104_device *d, uint32_t ch, uint8_t cmd, uint32_t offset,
                           const uint8_t *data, uint32_t n) {
    return guard([&] {
        channel(ch);
        buffer(data, n);
        require(offset <= 65535 && n <= (cmd == 0x18 ? 508U : 256U) &&
                    (cmd == 0x13 || cmd == 0x16 || cmd == 0x18),
                "invalid I2C write command/length");
        require(cmd != 0x18 || offset + n <= 65536, "I2C range wraps");
        Bytes p;
        if (cmd == 0x18) {
            put16(p, offset);
            put16(p, n);
        }
        append(p, data, n);
        exact(client(d).request(ch, cmd, p), 0);
    });
}
}
