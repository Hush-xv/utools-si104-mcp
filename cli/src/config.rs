//! Command-line configuration, read from a TOML file named `si104.toml`.
//!
//! Modeled on espflash's `cli/config.rs`: the file is edited by hand and is
//! looked up in the current directory, then in its parent, then in the
//! platform's configuration directory. Command-line arguments and the
//! `SI104_SERIAL` environment variable take precedence over it.
//!
//! ```toml
//! [connection]
//! serial = "SI104..."
//!
//! [i2c]
//! channel = 2
//! mode = 1
//! address = 0x42
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use directories::ProjectDirs;
use serde::Deserialize;

/// Name of the configuration file.
const FILENAME: &str = "si104.toml";

/// The file `Config::load` found, if any. The interactive shell shows it so
/// a remembered setting never comes as a surprise.
static IN_EFFECT: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Record which configuration file is in effect.
pub fn set_in_effect(path: Option<PathBuf>) {
    let _ = IN_EFFECT.set(path);
}

/// The configuration file in effect, if one was found.
pub fn in_effect() -> Option<&'static Path> {
    IN_EFFECT.get().and_then(|path| path.as_deref())
}

/// The section each key belongs to. Written anywhere else (above every
/// section, or inside another one) it gets a pointed error instead of
/// being ignored.
const KEY_SECTION: [(&str, &str); 5] = [
    ("serial", "connection"),
    ("channel", "i2c"),
    ("mode", "i2c"),
    ("bus_hz", "i2c"),
    ("address", "i2c"),
];

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Which adapter to talk to
    pub connection: Connection,
    /// Defaults for the I2C commands
    pub i2c: I2c,
    /// Named groups of connection and I2C defaults
    pub profiles: BTreeMap<String, Profile>,
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub serial: Option<String>,
    pub channel: Option<u32>,
    pub mode: Option<u8>,
    pub bus_hz: Option<u32>,
    pub address: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub serial: Option<String>,
    pub channel: u32,
    pub mode: u8,
    pub bus_hz: u32,
    pub address: Option<u32>,
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Connection {
    /// Serial number of the adapter; the first one found when unset
    pub serial: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct I2c {
    /// Channel used when `--ch` is not given, 0-3
    pub channel: Option<u32>,
    /// 0 = 100k, 1 = 400k, 2 = 1M, 3 = custom (`bus_hz` applies)
    pub mode: Option<u8>,
    /// Bus rate in Hz for `mode = 3`
    pub bus_hz: Option<u32>,
    /// Device the I2C commands talk to when `--addr` is not given, 0..0x7F
    /// (TOML takes it in hex: `address = 0x42`)
    pub address: Option<u32>,
}

impl Config {
    /// Load the configuration and report the file it came from, if any.
    /// A file that cannot be used is an error naming it.
    pub fn load() -> Result<(Self, Option<PathBuf>), String> {
        let path = Self::find_config_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Self::default(), None));
            }
            Err(error) => {
                let reason = crate::util::io_reason(&error);
                #[cfg(debug_assertions)]
                eprintln!(
                    "[debug] config::load: path={} result=cannot-read reason={reason}",
                    path.display()
                );
                return Err(format!(
                    "{}: cannot read configuration file: {reason}",
                    path.display()
                ));
            }
        };
        Self::parse(&text)
            .map(|config| (config, Some(path.clone())))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Parse the file text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = text.parse().map_err(|e| format!("not valid TOML: {e}"))?;
        Self::check_misplaced_keys(&table)?;
        let config: Config = table
            .try_into()
            .map_err(|e| format!("not a valid si104 configuration: {e}"))?;
        config.check_values()?;
        Ok(config)
    }

    /// A key typed outside its section is the likely mistake, so say where
    /// it belongs (espflash reports the same kind of error for misplaced
    /// keys): above every section, or inside another one.
    fn check_misplaced_keys(table: &toml::Table) -> Result<(), String> {
        for (key, section) in KEY_SECTION {
            if table.contains_key(key) {
                return Err(format!("'{key}' should be under [{section}]!"));
            }
        }
        for name in ["connection", "i2c"] {
            let Some(toml::Value::Table(inner)) = table.get(name) else {
                continue;
            };
            for (key, section) in KEY_SECTION {
                if section != name && inner.contains_key(key) {
                    return Err(format!(
                        "'{key}' should be under [{section}], not [{name}]!"
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_values(&self) -> Result<(), String> {
        Self::check_i2c_values(
            "i2c",
            self.i2c.channel,
            self.i2c.mode,
            self.i2c.bus_hz,
            self.i2c.address,
        )?;
        for (name, profile) in &self.profiles {
            Self::check_i2c_values(
                &format!("profiles.{name}"),
                profile.channel,
                profile.mode,
                profile.bus_hz,
                profile.address,
            )?;
            // A profile inherits what it leaves out, so its effective rate
            // must be valid too; else the first I2C command would be the one
            // to fail.
            let mode = profile.mode.or(self.i2c.mode);
            let bus_hz = profile.bus_hz.or(self.i2c.bus_hz);
            if mode == Some(3) && bus_hz.is_some_and(|hz| !(10_000..=1_000_000).contains(&hz)) {
                return Err(format!(
                    "profiles.{name} resolves to mode 3 with bus_hz = {}; bus_hz must be 10000..1000000",
                    bus_hz.unwrap()
                ));
            }
        }
        Ok(())
    }

    fn check_i2c_values(
        prefix: &str,
        channel: Option<u32>,
        mode: Option<u8>,
        bus_hz: Option<u32>,
        address: Option<u32>,
    ) -> Result<(), String> {
        if let Some(channel @ 4..) = channel {
            return Err(format!("{prefix}.channel must be 0..3, got {channel}"));
        }
        if let Some(mode @ 4..) = mode {
            return Err(format!("{prefix}.mode must be 0..3, got {mode}"));
        }
        if let Some(address @ 0x80..) = address {
            return Err(format!(
                "{prefix}.address must be 0..0x7F, got 0x{address:02X}"
            ));
        }
        if let Some(bus_hz) = bus_hz {
            if mode == Some(3) && !(10_000..=1_000_000).contains(&bus_hz) {
                return Err(format!(
                    "{prefix}.bus_hz must be 10000..1000000 when mode = 3, got {bus_hz}"
                ));
            }
        }
        Ok(())
    }

    /// Resolve one profile over the legacy defaults, then apply built-in defaults.
    pub fn resolve(&self, profile_name: Option<&str>) -> Result<Settings, String> {
        let profile = match profile_name {
            Some(name) => Some(self.profiles.get(name).ok_or_else(|| {
                let available = self.profiles.keys().cloned().collect::<Vec<_>>().join(", ");
                if available.is_empty() {
                    format!("unknown profile '{name}' (no profiles are configured)")
                } else {
                    format!("unknown profile '{name}'; available profiles: {available}")
                }
            })?),
            None => None,
        };
        Ok(Settings {
            serial: profile
                .and_then(|p| p.serial.clone())
                .or_else(|| self.connection.serial.clone()),
            channel: profile
                .and_then(|p| p.channel)
                .or(self.i2c.channel)
                .unwrap_or(0),
            mode: profile.and_then(|p| p.mode).or(self.i2c.mode).unwrap_or(0),
            bus_hz: profile
                .and_then(|p| p.bus_hz)
                .or(self.i2c.bus_hz)
                .unwrap_or(100_000),
            address: profile.and_then(|p| p.address).or(self.i2c.address),
        })
    }

    /// Current directory, then its parent, then the platform's configuration
    /// directory: a file next to the work wins over the global one.
    fn find_config_path() -> PathBuf {
        if let Ok(cwd) = std::env::current_dir() {
            let local = cwd.join(FILENAME);
            if local.exists() {
                return local;
            }
            if let Some(parent) = cwd.parent() {
                let workspace = parent.join(FILENAME);
                if workspace.exists() {
                    return workspace;
                }
            }
        }
        global_config_path().unwrap_or_else(|| Path::new(FILENAME).to_path_buf())
    }
}

/// `%APPDATA%\utools\si104\config\si104.toml` on Windows,
/// `~/.config/si104/si104.toml` on Linux and macOS.
fn global_config_path() -> Option<PathBuf> {
    ProjectDirs::from("rs", "utools", "si104").map(|dirs| dirs.config_dir().join(FILENAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
        assert_eq!(
            Config::parse("# only a comment\n").unwrap(),
            Config::default()
        );
    }

    #[test]
    fn reads_every_setting() {
        let config = Config::parse(
            "[connection]\nserial = \"SI104ABC\"\n\n[i2c]\nchannel = 2\nmode = 3\nbus_hz = 250000\naddress = 0x42\n",
        )
        .unwrap();
        assert_eq!(config.connection.serial.as_deref(), Some("SI104ABC"));
        assert_eq!(config.i2c.channel, Some(2));
        assert_eq!(config.i2c.mode, Some(3));
        assert_eq!(config.i2c.bus_hz, Some(250_000));
        assert_eq!(config.i2c.address, Some(0x42));
    }

    #[test]
    fn profile_overrides_only_the_settings_it_defines() {
        let config = Config::parse(
            "[connection]\nserial = \"BASE\"\n\n[i2c]\nchannel = 1\nmode = 3\nbus_hz = 250000\naddress = 0x50\n\n[profiles.lab]\nserial = \"LAB\"\nchannel = 2\naddress = 0x42\n",
        )
        .unwrap();

        assert_eq!(
            config.resolve(Some("lab")).unwrap(),
            Settings {
                serial: Some("LAB".into()),
                channel: 2,
                mode: 3,
                bus_hz: 250_000,
                address: Some(0x42),
            }
        );
        let base = config.resolve(None).unwrap();
        assert_eq!(base.serial.as_deref(), Some("BASE"));
        assert_eq!(base.channel, 1);
        assert_eq!(base.address, Some(0x50));
        // A profile that leaves the address out inherits it.
        let config =
            Config::parse("[i2c]\naddress = 0x50\n\n[profiles.lab]\nchannel = 2\n").unwrap();
        assert_eq!(config.resolve(Some("lab")).unwrap().address, Some(0x50));
        assert_eq!(
            Config::parse("").unwrap().resolve(None).unwrap().address,
            None
        );
    }

    #[test]
    fn unknown_profile_lists_available_names() {
        let config = Config::parse("[profiles.lab]\nchannel = 2\n").unwrap();
        assert_eq!(
            config.resolve(Some("desk")).unwrap_err(),
            "unknown profile 'desk'; available profiles: lab"
        );
    }

    #[test]
    fn profile_values_are_validated_with_their_names() {
        let error = Config::parse("[profiles.lab]\nchannel = 4\n").unwrap_err();
        assert_eq!(error, "profiles.lab.channel must be 0..3, got 4");
    }

    #[test]
    fn key_above_its_section_says_where_it_belongs() {
        let error = Config::parse("serial = \"SI104ABC\"\n").unwrap_err();
        assert_eq!(error, "'serial' should be under [connection]!");
        let error = Config::parse("channel = 2\n").unwrap_err();
        assert_eq!(error, "'channel' should be under [i2c]!");
        // The same mistake one level down.
        let error = Config::parse("[connection]\nchannel = 2\n").unwrap_err();
        assert_eq!(error, "'channel' should be under [i2c], not [connection]!");
        let error = Config::parse("[i2c]\nserial = \"SI104ABC\"\n").unwrap_err();
        assert_eq!(error, "'serial' should be under [connection], not [i2c]!");
        let error = Config::parse("address = 0x42\n").unwrap_err();
        assert_eq!(error, "'address' should be under [i2c]!");
    }

    #[test]
    fn a_profile_is_rejected_when_its_inherited_rate_is_invalid() {
        // mode 3 comes from the profile, the rate from [i2c] ...
        assert!(
            Config::parse("[i2c]\nmode = 1\nbus_hz = 5000\n\n[profiles.fast]\nmode = 3\n")
                .unwrap_err()
                .contains("profiles.fast resolves to mode 3 with bus_hz = 5000")
        );
        // ... and the other way round.
        assert!(
            Config::parse("[i2c]\nmode = 3\nbus_hz = 250000\n\n[profiles.p]\nbus_hz = 5000\n")
                .unwrap_err()
                .contains("profiles.p resolves to mode 3 with bus_hz = 5000")
        );
        // Inheriting a valid rate is fine.
        assert!(
            Config::parse("[i2c]\nmode = 3\nbus_hz = 250000\n\n[profiles.fast]\nmode = 3\n")
                .is_ok()
        );
    }

    #[test]
    fn unknown_keys_are_rejected_and_rate_boundaries_are_inclusive() {
        for text in [
            "serail = 1\n",
            "[connection]\nserail = \"SI104\"\n",
            "[i2c]\nfoo = 1\n",
            "[profiles.lab]\nfoo = 1\n",
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
        }
        assert!(Config::parse("[i2c]\nmode = 3\nbus_hz = 10000\n").is_ok());
        assert!(Config::parse("[i2c]\nmode = 3\nbus_hz = 1000000\n").is_ok());
    }

    #[test]
    fn values_out_of_range_are_rejected() {
        assert!(Config::parse("[i2c]\nchannel = 4\n")
            .unwrap_err()
            .contains("i2c.channel must be 0..3, got 4"));
        assert!(Config::parse("[i2c]\nmode = 3\nbus_hz = 5000\n")
            .unwrap_err()
            .contains("i2c.bus_hz must be 10000..1000000"));
        // The rate is only checked for custom mode.
        assert!(Config::parse("[i2c]\nmode = 1\nbus_hz = 5000\n").is_ok());
        assert_eq!(
            Config::parse("[profiles.sensor]\naddress = 0x80\n").unwrap_err(),
            "profiles.sensor.address must be 0..0x7F, got 0x80"
        );
        assert!(Config::parse("[i2c]\naddress = 0x7F\n").is_ok());
    }

    #[test]
    fn broken_toml_is_reported() {
        assert!(Config::parse("[connection\n")
            .unwrap_err()
            .starts_with("not valid TOML"));
        assert!(Config::parse("[i2c]\nchannel = \"two\"\n")
            .unwrap_err()
            .starts_with("not a valid si104 configuration"));
    }
}
