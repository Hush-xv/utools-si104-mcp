#include <algorithm>
#include <iostream>
#include <si104/si104.hpp>

int main(int argc, char **argv) {
    try {
        if (argc < 2) {
            for (const auto &d : si104::Device::enumerate())
                std::cout << d.serial << "\n";
            return 0;
        }
        const bool bench = argc > 2 && std::string(argv[2]) == "--loopback-test";
        si104::Device device(argv[1], SI104_SPI_ONLY);
        auto info = device.info();
        std::cout << "serial=" << info.serial << "\n";
        if (!bench) {
            std::cout << "Use --loopback-test only with MOSI-MISO connected and no peripheral.\n";
            return 0;
        }
        si104::SpiConfig config;
        try {
            for (unsigned bits : {8U, 16U, 32U})
                for (unsigned high : {0U, 1U}) {
                    config.data_bits = bits;
                    config.cs_active_high = uint8_t(high);
                    device.spi_configure(config);
                    si104::Bytes tx(64 * (bits / 8));
                    for (size_t i = 0; i < tx.size(); ++i)
                        tx[i] = uint8_t(i * 37 + 11);
                    if (device.spi_transfer(tx, uint32_t(tx.size())) != tx)
                        throw std::runtime_error("loopback mismatch");
                    const uint32_t mask = bits == 32 ? 0xffffffffU : (1U << bits) - 1;
                    std::vector<uint32_t> words(1024);
                    for (uint32_t i = 0; i < 1024; ++i)
                        words[i] = (i * 2654435761U) & mask;
                    device.spi_tx_words(words);
                    std::cout << "PASS bits=" << bits << " cs_high=" << high << " words=1024\n";
                }
        } catch (...) {
            try {
                device.spi_configure(si104::SpiConfig{});
            } catch (...) {
                // Preserve the original transfer error if recovery also fails.
            }
            throw;
        }
        device.spi_configure(si104::SpiConfig{});
        return 0;
    } catch (const si104::Error &e) {
        std::cerr << e.what() << " code=" << e.code
                  << " completion_unknown=" << e.completion_unknown << "\n";
        return 1;
    } catch (const std::exception &e) {
        std::cerr << e.what() << "\n";
        return 1;
    }
}
