use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegMap {
    pub slave: Slave,
    #[serde(default)]
    registers: Vec<Register>,
    #[serde(skip)]
    pub path: PathBuf,
    #[serde(skip)]
    pub image: Vec<u8>,
    #[serde(skip)]
    access: Vec<Access>,
}

#[derive(Debug, Clone)]
pub struct ActiveRegMap {
    pub map: RegMap,
    pub master_channel: u32,
    pub serial: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slave {
    pub channel: u32,
    pub address: u16,
    pub mode: String,
    pub register_width: u8,
    pub max_rate_hz: u32,
    #[serde(default)]
    default_value: u8,
    #[serde(default)]
    default_access: Access,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    address: u16,
    len: usize,
    access: Access,
    data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Rw,
    Ro,
    Wo,
    #[default]
    Deny,
}

impl RegMap {
    pub fn load(path: &Path) -> Result<Self, String> {
        #[cfg(debug_assertions)]
        eprintln!("[debug] regmap::load: path={} result=start", path.display());
        let result = (|| {
            let text = std::fs::read_to_string(path).map_err(|error| {
                let reason = crate::util::io_reason(&error);
                #[cfg(debug_assertions)]
                eprintln!(
                    "[debug] regmap::load: path={} result=cannot-read reason={reason}",
                    path.display()
                );
                format!("{}: cannot read map: {reason}", path.display())
            })?;
            let mut map: Self = toml::from_str(&text)
                .map_err(|error| format!("{}: invalid TOML map: {error}", path.display()))?;
            map.path = path.to_path_buf();
            map.validate()?;
            Ok(map)
        })();
        #[cfg(debug_assertions)]
        eprintln!(
            "[debug] regmap::load: path={} result={}",
            path.display(),
            if result.is_ok() { "ok" } else { "error" }
        );
        result
    }

    fn validate(&mut self) -> Result<(), String> {
        let channel = self.slave.channel;
        let address = self.slave.address;
        let mode = self.slave.mode.as_str();
        let register_width = self.slave.register_width;
        let max_rate_hz = self.slave.max_rate_hz;
        let default_value = self.slave.default_value;
        let default_access = self.slave.default_access;
        if channel > 3 {
            return Err(format!("slave.channel must be 0..3, got {channel}"));
        }
        if address > 0x7f {
            return Err(format!(
                "slave.address must be a 7-bit address, got 0x{address:X}"
            ));
        }
        if mode != "register" {
            return Err("slave.mode must be 'register'".into());
        }
        if register_width != 8 {
            return Err("register_width must be 8 in this version".into());
        }
        if !(10_000..=1_000_000).contains(&max_rate_hz) {
            return Err("max_rate_hz must be 10000..1000000".into());
        }

        self.image = vec![default_value; 256];
        self.access = vec![default_access; 256];
        let mut occupied = [false; 256];
        for register in &self.registers {
            if register.len == 0 || register.len != register.data.len() {
                return Err(format!(
                    "REG 0x{:02X}: len must equal data length (got len={}, data={})",
                    register.address,
                    register.len,
                    register.data.len()
                ));
            }
            let start = usize::from(register.address);
            let end = start
                .checked_add(register.len)
                .ok_or_else(|| format!("REG 0x{:02X} length is out of range", register.address))?;
            if end > 256 {
                return Err(format!(
                    "REG 0x{:02X} LEN {} exceeds the 8-bit register map",
                    register.address, register.len
                ));
            }
            if occupied[start..end].iter().any(|occupied| *occupied) {
                return Err(format!(
                    "REG 0x{:02X} overlaps another register block",
                    register.address
                ));
            }
            occupied[start..end].fill(true);
            self.image[start..end].copy_from_slice(&register.data);
            self.access[start..end].fill(register.access);
        }
        Ok(())
    }

    pub fn check_access(&self, address: u64, len: usize, write: bool) -> Result<(), String> {
        let start = usize::try_from(address).map_err(|_| "register address is out of range")?;
        let end = start
            .checked_add(len)
            .ok_or("register range is out of range")?;
        if len == 0 || end > 256 {
            return Err(format!("register range 0x{start:02X}+{len} exceeds 0xFF"));
        }
        for (offset, access) in self.access[start..end].iter().enumerate() {
            let allowed = matches!(
                (write, access),
                (true, Access::Rw | Access::Wo) | (false, Access::Rw | Access::Ro)
            );
            if !allowed {
                let reg = start + offset;
                let operation = if write { "write" } else { "read" };
                return Err(format!("register 0x{reg:02X} does not allow {operation}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::RegMap;

    const SAMPLE: &str = r#"
[slave]
channel = 2
address = 0x42
mode = "register"
register_width = 8
max_rate_hz = 100000
default_access = "deny"

[[registers]]
address = 0x00
len = 4
access = "rw"
data = [0xCA, 0xFE, 0xBA, 0xBE]

[[registers]]
address = 0x10
len = 1
access = "ro"
data = [0x42]

[[registers]]
address = 0x20
len = 1
access = "wo"
data = [0x55]
"#;

    #[test]
    fn validates_registers_and_access_ranges() {
        let mut map: RegMap = toml::from_str(SAMPLE).unwrap();
        map.validate().unwrap();
        assert_eq!(&map.image[..4], &[0xCA, 0xFE, 0xBA, 0xBE]);
        assert_eq!(map.image[0x20], 0x55);
        assert!(map.check_access(0, 4, true).is_ok());
        assert!(map.check_access(0x10, 1, false).is_ok());
        assert!(map.check_access(0x10, 1, true).is_err());
        assert!(map.check_access(0x20, 1, true).is_ok());
        assert!(map.check_access(0x20, 1, false).is_err());
        assert!(map.check_access(3, 2, false).is_err());
        assert!(map.check_access(0xFF, 2, true).is_err());
    }

    #[test]
    fn a_missing_file_is_reported_in_english() {
        let path = std::env::temp_dir().join("si104-no-such-map.toml");
        let error = RegMap::load(&path).unwrap_err();
        assert!(
            error.ends_with(": cannot read map: no such file or folder (os error 2)"),
            "{error}"
        );
    }

    #[test]
    fn rejects_invalid_lengths_and_overlaps() {
        for invalid in [
            SAMPLE.replace("len = 4", "len = 3"),
            format!("{SAMPLE}\n[[registers]]\naddress = 0x02\nlen = 1\naccess = \"rw\"\ndata = [0]\n"),
            format!("{SAMPLE}\n[[registers]]\naddress = 0xFF\nlen = 2\naccess = \"rw\"\ndata = [0, 0]\n"),
        ] {
            let mut map: RegMap = toml::from_str(&invalid).unwrap();
            assert!(map.validate().is_err(), "{invalid}");
        }
    }
}
