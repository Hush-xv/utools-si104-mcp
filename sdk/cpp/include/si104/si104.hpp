#pragma once
#include "si104.h"
#include <array>
#include <limits>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>
namespace si104 {
using Bytes = std::vector<uint8_t>;
class Error : public std::runtime_error {
  public:
    int code, backend_code;
    uint16_t firmware_status;
    bool completion_unknown;
    explicit Error(const si104_error_info &e)
        : std::runtime_error(e.message), code(e.code), backend_code(e.backend_code),
          firmware_status(e.firmware_status), completion_unknown(e.completion_unknown != 0) {}
};
inline void check(int result) {
    if (result)
        throw Error(*si104_last_error());
}
inline uint32_t size32(size_t size) {
    if (size > std::numeric_limits<uint32_t>::max())
        throw std::invalid_argument("buffer too large");
    return uint32_t(size);
}
struct SpiConfig : si104_spi_config {
    SpiConfig() {
        static_cast<si104_spi_config &>(*this) = {};
        data_bits = 8;
        sclk_hz = 1000000;
        timeout_ms = 1000;
        prefer_dma = 1;
    }
};
struct I2cConfig : si104_i2c_config {
    I2cConfig() {
        static_cast<si104_i2c_config &>(*this) = {};
        bus_hz = 100000;
        slave_addr = 0x30;
        timeout_ms = 1000;
    }
};
class Device {
    si104_device *handle_ = nullptr;

  public:
    explicit Device(const std::string &serial = "", uint32_t interfaces = SI104_ALL_INTERFACES,
                    uint32_t usb_timeout_ms = 3000) {
        check(si104_open(serial.empty() ? nullptr : serial.c_str(), interfaces, usb_timeout_ms,
                         &handle_));
    }
    ~Device() { si104_close(handle_); }
    Device(const Device &) = delete;
    Device &operator=(const Device &) = delete;
    Device(Device &&other) noexcept : handle_(std::exchange(other.handle_, nullptr)) {}
    Device &operator=(Device &&other) noexcept {
        if (this != &other) {
            si104_close(handle_);
            handle_ = std::exchange(other.handle_, nullptr);
        }
        return *this;
    }
    void close() noexcept { si104_close(std::exchange(handle_, nullptr)); }
    static std::vector<si104_usb_info> enumerate() {
        size_t count = 0;
        auto rc = si104_enumerate(nullptr, 0, &count);
        if (rc != SI104_BUFFER)
            check(rc);
        for (unsigned attempt = 0; attempt < 3; ++attempt) {
            std::vector<si104_usb_info> devices(count);
            size_t actual = 0;
            rc = si104_enumerate(devices.data(), devices.size(), &actual);
            if (rc == SI104_BUFFER) {
                count = actual;
                continue;
            }
            check(rc);
            devices.resize(actual);
            return devices;
        }
        throw std::runtime_error("USB device list keeps changing");
    }
    void set_usb_timeout(uint32_t ms) { check(si104_set_usb_timeout(handle_, ms)); }
    si104_info info(uint32_t interface_number = SI104_SPI) {
        si104_info result{};
        check(si104_get_info(handle_, interface_number, &result));
        return result;
    }
    Bytes request(uint32_t interface_number, uint8_t command, const Bytes &payload = {}) {
        std::array<uint8_t, 512> reply{};
        uint32_t size = uint32_t(reply.size());
        check(si104_request(handle_, interface_number, command, payload.data(),
                            size32(payload.size()), reply.data(), &size));
        return Bytes(reply.begin(), reply.begin() + size);
    }
    Bytes ping(uint32_t interface_number = SI104_SPI) { return request(interface_number, 1); }
    Bytes version(uint32_t interface_number = SI104_SPI) { return request(interface_number, 2); }
    Bytes status(uint32_t interface_number = SI104_SPI) { return request(interface_number, 3); }
    Bytes runtime(uint32_t interface_number = SI104_SPI) { return request(interface_number, 4); }
    Bytes capabilities(uint32_t interface_number = SI104_SPI) {
        return request(interface_number, 6);
    }
    Bytes limits(uint32_t interface_number = SI104_SPI) { return request(interface_number, 7); }
    void spi_configure(const SpiConfig &config) { check(si104_spi_configure(handle_, &config)); }
    Bytes spi_transfer(const Bytes &tx, uint32_t rx_size = 0, uint32_t flags = 1) {
        if (rx_size > 512)
            throw std::invalid_argument("SPI RX exceeds 512 bytes");
        Bytes rx(rx_size);
        check(si104_spi_transfer(handle_, tx.data(), size32(tx.size()), rx.data(), rx_size, flags));
        return rx;
    }
    void spi_tx_words(const std::vector<uint32_t> &words, uint32_t flags = 1) {
        check(si104_spi_tx_words(handle_, words.data(), size32(words.size()), flags));
    }
    void spi_abort() { request(SI104_SPI, 0x22); }
    Bytes spi_tx_status() { return request(SI104_SPI, 0x26); }
    void i2c_configure(uint32_t channel, const I2cConfig &config) {
        check(si104_i2c_configure(handle_, channel, &config));
    }
    Bytes i2c_transfer(uint32_t channel, uint32_t address, const Bytes &tx = {},
                       uint32_t rx_size = 0, bool monitor_vcc = false,
                       si104_vcc_info *vcc = nullptr) {
        if (rx_size > 512)
            throw std::invalid_argument("I2C RX exceeds 512 bytes");
        Bytes rx(rx_size);
        check(si104_i2c_transfer(handle_, channel, address, tx.data(), size32(tx.size()), rx.data(),
                                 rx_size, monitor_vcc, vcc));
        return rx;
    }
    Bytes i2c_read_buffer(uint32_t channel, uint8_t command, uint32_t size, uint32_t offset = 0) {
        if (size > 512)
            throw std::invalid_argument("I2C RX exceeds 512 bytes");
        Bytes data(size);
        check(si104_i2c_read_buffer(handle_, channel, command, offset, data.data(), &size));
        data.resize(size);
        return data;
    }
    void i2c_write_buffer(uint32_t channel, uint8_t command, const Bytes &data,
                          uint32_t offset = 0) {
        check(si104_i2c_write_buffer(handle_, channel, command, offset, data.data(),
                                     size32(data.size())));
    }
    Bytes i2c_slave_read(uint32_t ch, uint32_t size) { return i2c_read_buffer(ch, 0x12, size); }
    void i2c_slave_write(uint32_t ch, const Bytes &data) { i2c_write_buffer(ch, 0x13, data); }
    Bytes i2c_mailbox_pop(uint32_t ch, uint32_t size = 512) {
        return i2c_read_buffer(ch, 0x17, size);
    }
    void i2c_mailbox_push(uint32_t ch, const Bytes &data) { i2c_write_buffer(ch, 0x16, data); }
    Bytes i2c_reg_read(uint32_t ch, uint32_t offset, uint32_t size) {
        return i2c_read_buffer(ch, 0x19, size, offset);
    }
    void i2c_reg_write(uint32_t ch, uint32_t offset, const Bytes &data) {
        i2c_write_buffer(ch, 0x18, data, offset);
    }
    Bytes i2c_reg_reply(uint32_t ch, uint32_t offset, uint32_t size) {
        return i2c_read_buffer(ch, 0x1a, size, offset);
    }
    void i2c_abort(uint32_t ch) { request(ch, 0x14); }
    void i2c_reset(uint32_t ch) { request(ch, 0x15); }
};
} // namespace si104
