#pragma once
#include "si104/si104.h"
#include <array>
#include <chrono>
#include <cstring>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <vector>
namespace si104_impl {
using Bytes = std::vector<uint8_t>;
struct Failure : std::runtime_error {
    int code, backend;
    uint16_t firmware;
    bool unknown;
    Failure(int c, const std::string &message, int b = 0, uint16_t f = 0, bool u = false)
        : std::runtime_error(message), code(c), backend(b), firmware(f), unknown(u) {}
};
inline void require(bool value, const char *message) {
    if (!value)
        throw Failure(SI104_INVALID, message);
}
inline uint16_t u16(const uint8_t *p) { return uint16_t(p[0]) | (uint16_t(p[1]) << 8); }
inline uint32_t u32(const uint8_t *p) { return u16(p) | (uint32_t(u16(p + 2)) << 16); }
inline void put16(Bytes &b, uint32_t v) {
    b.push_back(uint8_t(v));
    b.push_back(uint8_t(v >> 8));
}
inline void put32(Bytes &b, uint32_t v) {
    put16(b, v);
    put16(b, v >> 16);
}
inline void append(Bytes &b, const uint8_t *p, uint32_t n) {
    if (n)
        b.insert(b.end(), p, p + n);
}
inline void exact(const Bytes &b, size_t n) {
    if (b.size() != n)
        throw Failure(SI104_PROTOCOL, "unexpected response payload length");
}
struct Transport {
    virtual ~Transport() = default;
    virtual void write(uint32_t interface_number, const Bytes &, unsigned timeout) = 0;
    virtual Bytes read(uint32_t interface_number, unsigned timeout) = 0;
    virtual unsigned max_packet(uint32_t interface_number) const = 0;
};
std::vector<si104_usb_info> enumerate_usb();
std::unique_ptr<Transport> open_usb(const char *serial, uint32_t mask);
struct Client {
    std::unique_ptr<Transport> transport;
    std::recursive_mutex mutex;
    uint32_t mask, timeout;
    std::array<uint16_t, 5> sequence{};
    Client(std::unique_ptr<Transport> t, uint32_t m, uint32_t ms);
    Bytes request(uint32_t interface_number, uint8_t command, const Bytes &payload);
    void configure_spi(const si104_spi_config &);
    void spi(const uint8_t *, uint32_t, uint8_t *, uint32_t, uint32_t);
    void words(const uint32_t *, uint32_t, uint32_t);
    void staged(const uint8_t *, uint32_t, uint32_t);
};
} // namespace si104_impl
struct si104_device {
    si104_impl::Client client;
    si104_device(std::unique_ptr<si104_impl::Transport> t, uint32_t m, uint32_t ms)
        : client(std::move(t), m, ms) {}
};
