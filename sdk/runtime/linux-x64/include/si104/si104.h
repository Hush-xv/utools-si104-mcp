#ifndef SI104_SDK_H
#define SI104_SDK_H
#include <stddef.h>
#include <stdint.h>
#if defined(_WIN32)
#if defined(SI104_BUILD)
#define SI104_API __declspec(dllexport)
#else
#define SI104_API __declspec(dllimport)
#endif
#else
#define SI104_API __attribute__((visibility("default")))
#endif
#ifdef __cplusplus
extern "C" {
#endif
typedef struct si104_device si104_device;
enum si104_result {
    SI104_OK = 0,
    SI104_INVALID = -1,
    SI104_NOT_FOUND = -2,
    SI104_BUSY = -3,
    SI104_TIMEOUT = -4,
    SI104_DISCONNECTED = -5,
    SI104_PROTOCOL = -6,
    SI104_UNSUPPORTED = -7,
    SI104_IO = -8,
    SI104_BUFFER = -9,
    SI104_FIRMWARE = -10,
    SI104_AMBIGUOUS = -11
};
enum {
    SI104_I2C0 = 0,
    SI104_I2C1 = 1,
    SI104_I2C2 = 2,
    SI104_I2C3 = 3,
    SI104_SPI = 4,
    SI104_ALL_INTERFACES = 31,
    SI104_SPI_ONLY = 16
};
typedef struct {
    int32_t code, backend_code;
    uint16_t firmware_status;
    uint8_t completion_unknown, reserved;
    char message[256];
} si104_error_info;
typedef struct {
    uint16_t vid, pid;
    uint8_t bus, address;
    char serial[64];
} si104_usb_info;
typedef struct {
    uint32_t model, firmware_version;
    uint8_t uuid[16];
    char serial[40];
} si104_info;
typedef struct {
    uint32_t data_bits, sclk_hz, timeout_ms;
    uint8_t role, cpol, cpha, lsb_first, io_mode, prefer_dma, cs_active_high, reserved;
} si104_spi_config;
typedef struct {
    uint32_t bus_hz;
    uint16_t slave_addr, timeout_ms;
    uint8_t role, mode, addr_10bit, slave_mode, reg_addr_16bit, data_16bit, data_big_endian,
        reserved;
} si104_i2c_config;
typedef struct {
    uint32_t adc_mv, threshold_mv, adc_valid, output_enabled;
} si104_vcc_info;

/* ABI 1.0. Error detail belongs to the calling thread until its next SDK call. */
SI104_API uint32_t si104_abi_version(void);
SI104_API const si104_error_info *si104_last_error(void);
/* count is the total matching devices; BUFFER means capacity is too small. */
SI104_API int si104_enumerate(si104_usb_info *items, size_t capacity, size_t *count);
/* NULL/empty serial is accepted only when exactly one matching device exists.
 * Claims only interface_mask bits 0..4. Does not detach kernel drivers or reset USB. */
SI104_API int si104_open(const char *serial, uint32_t interface_mask, uint32_t usb_timeout_ms,
                         si104_device **out);
/* No concurrent call may race close. NULL is safe. Other calls serialize per handle. */
SI104_API void si104_close(si104_device *device);
SI104_API int si104_set_usb_timeout(si104_device *device, uint32_t timeout_ms);
SI104_API int si104_get_info(si104_device *device, uint32_t interface_number, si104_info *info);
/* Advanced protocol access, payload/reply <=512 bytes. Never replays an OUT.
 * reply_size is capacity on entry, actual length on success. A 512-byte buffer
 * avoids a capacity error after a command has already executed. No OTA interface. */
SI104_API int si104_request(si104_device *device, uint32_t interface_number, uint8_t command,
                            const uint8_t *payload, uint32_t payload_size, uint8_t *reply,
                            uint32_t *reply_size);
SI104_API int si104_spi_configure(si104_device *device, const si104_spi_config *config);
/* Long TX is master single-I/O, 8/16/32 bits, <=1024 words, RX size zero.
 * A TX-only call may have NULL rx. Short full-duplex remains TX<=504/RX<=512. */
SI104_API int si104_spi_transfer(si104_device *device, const uint8_t *tx, uint32_t tx_size,
                                 uint8_t *rx, uint32_t rx_size, uint32_t flags);
/* Packs complete words little-endian; rejects values exceeding configured width. */
SI104_API int si104_spi_tx_words(si104_device *device, const uint32_t *words, uint32_t count,
                                 uint32_t flags);
SI104_API int si104_i2c_configure(si104_device *device, uint32_t channel,
                                  const si104_i2c_config *config);
SI104_API int si104_i2c_transfer(si104_device *device, uint32_t channel, uint32_t address,
                                 const uint8_t *tx, uint32_t tx_size, uint8_t *rx, uint32_t rx_size,
                                 uint32_t monitor_vcc, si104_vcc_info *vcc);
/* Read commands: 0x12 slave, 0x17 mailbox, 0x19 register, 0x1A register reply.
 * Write commands: 0x13 slave, 0x16 mailbox, 0x18 register. No implicit splitting. */
SI104_API int si104_i2c_read_buffer(si104_device *device, uint32_t channel, uint8_t command,
                                    uint32_t offset, uint8_t *data, uint32_t *size);
SI104_API int si104_i2c_write_buffer(si104_device *device, uint32_t channel, uint8_t command,
                                     uint32_t offset, const uint8_t *data, uint32_t size);
#ifdef __cplusplus
}
#endif
#endif
