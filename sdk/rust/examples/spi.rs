use si104::{Device, SpiConfig, SPI_ONLY};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        println!("{:?}", Device::enumerate()?);
        return Ok(());
    }
    let dev = Device::open(Some(&args[1]), SPI_ONLY, 3000)?;
    println!("serial={}", dev.info(4)?.serial);
    if args.get(2).map(String::as_str) != Some("--loopback-test") {
        return Ok(());
    }
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        for bits in [8_u32, 16, 32] {
            for high in [0_u8, 1] {
                dev.spi_configure(&SpiConfig {
                    data_bits: bits,
                    cs_active_high: high,
                    ..Default::default()
                })?;
                let tx: Vec<u8> = (0..64 * (bits / 8)).map(|i| (i * 37 + 11) as u8).collect();
                if dev.spi_transfer(&tx, tx.len() as u32, 1)? != tx {
                    return Err("loopback mismatch".into());
                }
                let mask = if bits == 32 {
                    u32::MAX
                } else {
                    (1 << bits) - 1
                };
                let words: Vec<u32> = (0..1024_u32)
                    .map(|i| i.wrapping_mul(2654435761) & mask)
                    .collect();
                dev.spi_tx_words(&words, 1)?;
                println!("PASS bits={bits} cs_high={high} words=1024");
            }
        }
        Ok(())
    })();
    let restore = dev.spi_configure(&SpiConfig::default());
    result?;
    restore?;
    Ok(())
}
