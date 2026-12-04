"""Read-only by default. Explicit --loopback-test sends data on the MOSI-MISO fixture."""

import argparse
from si104 import Device, SpiConfig

p = argparse.ArgumentParser()
p.add_argument("--serial")
p.add_argument("--loopback-test", action="store_true")
args = p.parse_args()
if not args.serial:
    print(Device.enumerate())
else:
    with Device(args.serial, interfaces=Device.SPI_ONLY) as dev:
        print({"serial": dev.info()["serial"]})
        if args.loopback_test:
            try:
                for bits in (8, 16, 32):
                    for high in (False, True):
                        dev.spi_configure(
                            SpiConfig(data_bits=bits, cs_active_high=high)
                        )
                        tx = bytes((i * 37 + 11) & 255 for i in range(64 * (bits // 8)))
                        if dev.spi_transfer(tx, len(tx)) != tx:
                            raise RuntimeError("loopback mismatch")
                        dev.spi_tx_words(
                            ((i * 2654435761) & ((1 << bits) - 1) for i in range(1024))
                        )
                        print(f"PASS bits={bits} cs_high={int(high)} words=1024")
            except BaseException:
                try:
                    dev.spi_configure(SpiConfig())
                except Exception:
                    pass
                raise
            else:
                dev.spi_configure(SpiConfig())
