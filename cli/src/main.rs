//! si104 CLI - command-line debug shell for the UTools-SI104 USB adapter.
//!
//! Semantics ported from the MCP server (mcp_server/server.py), where they
//! were verified on hardware:
//! - scan allowlist: only (code=-10, firmware_status 7) means "no device";
//!   a timeout aborts the scan
//! - register access rides i2c_transfer's pointer phase; the crate's
//!   i2c_read_buffer/i2c_write_buffer are rejected by firmware 1.3
//! - VCC and channel-status commands go to the I2C interfaces 0-3
//! - a live slave channel whose address and logic mode match the request is
//!   reused, not reconfigured (firmware keeps channel config across USB
//!   sessions); push/pop imply mailbox logic
//!
//! Settings come from the command line, the environment and `si104.toml`,
//! in that order (see `config.rs`). Output is plain aligned text in the
//! style of espflash's `board-info` and `list-ports`.
//!
//! Output is ASCII: Windows consoles here run GBK and mangle CJK.
//! Exit codes: 0 ok, 1 device error, 2 argument or configuration error.

mod config;
mod interrupt;
mod journal;
mod regmap;
mod script;
mod shell;
mod ui;
mod util;
mod watch;

use clap::builder::TypedValueParser;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use colored::Colorize;
use serde_json::{json, Value};
use si104::{Device, Error, I2cConfig, SpiConfig, ALL_INTERFACES};
use std::io::IsTerminal;
use std::path::Path;
use std::process::exit;
use std::sync::Mutex;
use std::time::Duration;

/// The journal is one for the process: tests that write a log line take
/// turns, so that one test's line is not another's.
#[cfg(test)]
pub(crate) static JOURNAL_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Per-address probe timeout for `scan` (ms).
const PROBE_TIMEOUT_MS: u16 = 50;

/// A single write of this many bytes or more took the adapter offline for
/// minutes on hardware, with an SI104 register-mode slave answering: its
/// register mirror is addressed in 256-byte pages. Said at the write, not
/// refused.
const BIG_WRITE: usize = 320;
const BIG_WRITE_HINT: &str = "a single write of 320 B or more to an SI104 register-mode slave took the adapter offline for minutes on hardware; its register mirror is addressed in 256-byte pages";

/// The only adapter model seen so far; any other prints as a number.
const SI104_MODEL: u32 = 0x5349_0104;

/// The adapter model as a name; any other model prints as a number.
fn model_name(model: u32) -> String {
    if model == SI104_MODEL {
        "UTools-SI104".to_string()
    } else {
        format!("model 0x{model:08X}")
    }
}

/// Err carries the process exit code.
pub type CmdResult<T> = Result<T, i32>;

/// What a command acts on when the user did not say so explicitly. Filled
/// from the command line, the environment and the configuration file, in
/// that order of precedence.
#[derive(Clone, Default)]
pub struct Ctx {
    pub serial: Option<String>,
    /// Explicit startup or shell adapter choice. Some(None) selects auto.
    pub serial_override: Option<Option<String>>,
    pub profile: Option<String>,
    /// Channel used by commands that accept `--ch` and were not given
    /// one. The interactive shell can change it with `ch N`.
    pub channel: u32,
    /// Speed for the I2C commands when `--rate` is not given.
    pub mode: u8,
    pub bus_hz: u32,
    /// I2C target device address the interactive shell's `addr` word
    /// selected; the commands that take `--addr` use it when the option
    /// is not given.
    pub addr: Option<u64>,
    /// Role of the session channel as of the last status query: `Some(true)`
    /// is a slave, `Some(false)` a master, `None` unknown. Only the shell
    /// sets it, for its prompt.
    pub role: Option<bool>,
    /// `--json` at startup: each command of the session prints a JSON
    /// object. A line's own `--json` adds to it.
    pub json: bool,
    /// The register map loaded in this shell session, if any.
    pub active_regmap: Option<regmap::ActiveRegMap>,
    /// Parsed map for the command currently running in the shell.
    pub pending_regmap: Option<regmap::RegMap>,
}

/// Copyable examples shown at the end of `--help`.
const ROOT_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104                                        Interactive shell; `help quickstart` lists the common steps\n",
    "  si104 scan                                   List the I2C addresses that answer on channel 0\n",
    "  si104 read 0x20 4 --addr 0x45                Read 4 bytes at register 0x20\n",
    "  si104 write 0x20 11 22 33 44 --addr 0x45     Write four bytes to register 0x20\n",
    // `--tx` is a byte string: 20 is the one register-pointer byte, where
    // 2000 would be two bytes and write 0x00 into register 0x20.
    "  si104 i2c --addr 0x45 --tx 20 --rx 2         Point at register 0x20, then read 2 bytes\n",
    "  si104 spi --tx a55a --rx 2                   Check a D0-to-D1 loopback connection\n",
    "  si104 --script init.si104                    Run the shell lines of a file; stop at the first that fails\n",
);
const I2C_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 i2c --addr 0x45 --tx 20 --rx 2         Point at register 0x20, then read 2 bytes (what `read 0x20 2` does)\n",
    "  si104 i2c --addr 0x45 --tx aabbccdd          Write only: these 4 bytes, nothing read\n",
    "  si104 i2c --addr 0x45 --rx 16 --rate 400k    Read only, at 400 kHz\n",
);
const READ_REGS_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 read 0x20 4 --addr 0x45              Read 4 bytes at register 0x20\n",
    "  si104 read 0x1234 2 --reg16 --addr 0x45    16-bit register address\n",
    "  si104 read 0x20 --addr10 --addr 0x155      10-bit device address\n",
);
const WRITE_REGS_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 write 0x20 11 22 33 44 --addr 0x45   Write four bytes to register 0x20\n",
    "  si104 write 0x20 aa --addr10 --addr 0x155  Write one byte, 10-bit device addressing\n",
);
const SLAVE_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 slave configure 0x42 --ch 2 --logic raw\n",
    "  si104 slave write cafebabe --ch 2                Data a master will read\n",
    "  si104 slave read 4 --ch 2                        Data a master wrote\n",
    "  si104 slave push aabb --ch 2                     Add bytes to the mailbox\n",
    "\nWithout --ch the session channel is used, or the adapter's one slave channel when the session channel is a master.\n",
);
const SPI_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 spi --tx a55ac35c --rx 4                 D0-to-D1 loopback reads the same bytes back\n",
    "  si104 spi --tx 00ff --rx 2 --hz 10M --bits 16\n",
);
const RAW_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 raw 0 0x1F          Query the shared VCC rail\n",
    "  si104 raw 2 0x1C 0001     Map register high byte 0x01 into slot 0 (TM section 8)\n",
);
const VCC_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 vcc                       Show the pull-up supply state\n",
    "  si104 vcc --on                  Turn the pull-up supply on\n",
    "  si104 vcc --off --persist       Turn it off and keep that across power cycles\n",
);
const COMP_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 comp bash > si104.bash           Write one shell's completion script to a file\n",
    "  si104 comp powershell > si104.ps1\n",
);
const CONFIG_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 config                           The file, profile, adapter and I2C defaults in effect\n",
    "  si104 --profile lab config             The same, as the profile `lab` resolves them\n",
);
const LIST_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 list                             Serial, USB ids and position of each adapter\n",
);
const INFO_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 info                             Model, protocol, each channel's role and the pull-up supply\n",
    "  si104 info --verbose                   Also identity, counters, capabilities and channel status\n",
    "  si104 info --iic 2                      Channel 2 status\n",
);
const MAP_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 map examples/slave-register.toml    Set up a register slave from a file\n",
    "\nUse another channel as the master. In the shell, `map` also selects the slave address.\nMap access rules apply to this shell's read/write only; other masters bypass them.\n",
);
const SCAN_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 scan                             Channel 0 at 100 kHz, addresses 0x08..0x77\n",
    "  si104 scan --ch 2 --rate 400k          Another channel, faster\n",
    "  si104 scan --first 0x20 --last 0x2f    One range of addresses only\n",
);
const RESET_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 reset --ch 2    Reset channel 2 to master mode\n",
);
const ABORT_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 abort --ch 2    Cancel a stuck transfer\n",
);
const SPITX_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 spitx --tx a55a5a5a --bits 16        Two 16-bit words: a55a and 5a5a\n",
    "  si104 spitx --tx a55a --bits 16 --hz 10M   One 16-bit word at 10 MHz\n",
);
const SPIST_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 spist                            done_ok after a `spitx` of more than 504 bytes: the upload completed\n",
);
const SPISTOP_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 spistop                          Cancel a long send or a transfer that does not finish\n",
);
const WATCH_EXAMPLES: &str = concat!(
    "Examples:\n",
    "  si104 watch read 0x20 4 --addr 0x45                   Channel 0, every 500 ms, until Ctrl+C\n",
    "  si104 watch read 0x20 4 --interval 200ms --addr 0x45\n",
    "  si104 watch vcc --count 10                            The pull-up supply, ten samples\n",
    "  si104 watch --interval 1s scan                        The options go before the command as well\n",
);

#[derive(Parser)]
#[command(
    name = "si104",
    version,
    about = "UTools-SI104 USB-to-I2C/SPI adapter debug CLI",
    after_help = ROOT_EXAMPLES
)]
pub struct Cli {
    /// Adapter serial; also read from SI104_SERIAL and si104.toml. Omit to
    /// use the first adapter found
    #[arg(
        long,
        global = true,
        env = "SI104_SERIAL",
        help_heading = "Global options"
    )]
    pub serial: Option<String>,

    /// Use named connection and I2C defaults from si104.toml. Global, so it
    /// reads the same before or after the command; inside the interactive
    /// shell it only applies at start (switch with `profile NAME`)
    #[arg(
        long,
        global = true,
        value_name = "NAME",
        help_heading = "Global options"
    )]
    pub profile: Option<String>,

    /// Also write the operation log to the default folder: one file per day
    /// for one-shot commands; the interactive shell writes one per session
    /// there unless --no-log is given (a shell fed from a pipe uses the day's file)
    #[arg(long, global = true, help_heading = "Global options")]
    pub log: bool,

    /// Append the operation log to this file
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        help_heading = "Global options"
    )]
    pub log_file: Option<std::path::PathBuf>,

    /// Leave no file behind: no operation log and no saved input history
    /// (the interactive shell writes both by default)
    #[arg(
        long,
        global = true,
        conflicts_with_all = ["log", "log_file"],
        help_heading = "Global options"
    )]
    pub no_log: bool,

    /// Print one versioned JSON object per command, with structured failures;
    /// the shell's own words stay text
    #[arg(long, global = true, help_heading = "Global options")]
    pub json: bool,

    /// Run the shell lines of this file in a fresh session, then exit. The
    /// first line that fails ends the run with its exit code
    #[arg(long, value_name = "FILE")]
    pub script: Option<std::path::PathBuf>,

    /// Omit to enter the interactive shell
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "kebab-case")]
pub enum SlaveAction {
    Read,
    Write,
    Push,
    Pop,
    Configure,
}

/// The slave logic modes by name, as `--logic` takes them. The numbers
/// still work, as aliases.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum SlaveMode {
    #[value(alias = "0")]
    Raw,
    #[value(alias = "1")]
    Mailbox,
    #[value(alias = "2")]
    Register,
}

/// `--logic` reads the mode's name, or its number, as the SDK takes it.
fn slave_mode_parser() -> impl clap::builder::TypedValueParser<Value = u8> + 'static {
    clap::builder::EnumValueParser::<SlaveMode>::new().map(|mode| mode as u8)
}

#[derive(Clone, Subcommand)]
pub enum Commands {
    /// Generate completion scripts
    #[command(name = "comp", after_help = COMP_EXAMPLES)]
    Completions { shell: Shell },

    /// Show effective configuration
    #[command(name = "config", after_help = CONFIG_EXAMPLES)]
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommands>,
    },

    /// List connected adapters
    #[command(name = "list", after_help = LIST_EXAMPLES)]
    Enumerate,

    /// Show adapter details
    #[command(name = "info", after_help = INFO_EXAMPLES)]
    Info {
        /// Show only this I2C channel's status, 0-3
        #[arg(long = "iic")]
        channel: Option<u32>,
        /// Include runtime data, capabilities, limits and all status fields
        #[arg(long)]
        verbose: bool,
    },

    /// Read or set the shared VCC supply
    #[command(name = "vcc", after_help = VCC_EXAMPLES)]
    Vcc {
        /// I2C channel, 0-3; default: session/config (0)
        #[arg(long = "ch")]
        channel: Option<u32>,
        /// Turn the output on
        #[arg(long)]
        on: bool,
        /// Turn the output off
        #[arg(long, conflicts_with = "on")]
        off: bool,
        /// Firmware keeps the requested --on or --off setting across power cycles
        #[arg(long)]
        persist: bool,
    },

    /// Send an I2C transfer
    ///
    /// Hidden from help and completion: `read` / `write` are the register
    /// way, and this raw form is for devices and slaves without register
    /// pointers. Still fully functional; `si104 i2c --help` documents it.
    #[command(name = "i2c", hide = true, after_help = I2C_EXAMPLES)]
    I2c {
        /// I2C channel, 0-3; default: session/config (0)
        #[arg(long = "ch")]
        channel: Option<u32>,
        /// Target device address; defaults to the shell's `addr` when one is set
        #[arg(long = "addr")]
        address: Option<String>,
        /// Hex bytes to write, at most 504 (`20` is one byte, `2000` is two)
        #[arg(long)]
        tx: Option<String>,
        /// Bytes to read, 0..512 (506 with --vcc-mon); decimal or `0x` hex
        #[arg(long, default_value_t = 0, value_parser = util::parse_count)]
        rx: u32,
        /// I2C rate: 100k, 400k, 1m or 10k-1m (e.g. 250k)
        #[arg(long)]
        rate: Option<String>,
        /// Timeout in ms (or with a unit: 500ms, 2s); 0 uses the 1000 ms default
        #[arg(long, default_value_t = 1000, value_parser = util::parse_i2c_timeout)]
        timeout: u16,
        /// 10-bit addressing
        #[arg(long)]
        addr10: bool,
        /// Sample the VCC rail during this transfer
        #[arg(long)]
        vcc_mon: bool,
    },

    /// Find I2C devices; the shell selects a single match
    #[command(name = "scan", after_help = SCAN_EXAMPLES)]
    Scan {
        /// I2C channel, 0-3; default: session/config (0)
        #[arg(long = "ch")]
        channel: Option<u32>,
        /// First address to probe
        #[arg(long, default_value = "0x08")]
        first: String,
        /// Last address to probe
        #[arg(long, default_value = "0x77")]
        last: String,
        /// I2C rate: 100k, 400k, 1m or 10k-1m (e.g. 250k)
        #[arg(long)]
        rate: Option<String>,
    },

    /// Read device registers
    #[command(name = "read", after_help = READ_REGS_EXAMPLES)]
    ReadRegs {
        /// I2C channel, 0-3; default: session/config (0)
        #[arg(long = "ch")]
        channel: Option<u32>,
        /// Target device address; defaults to the shell's `addr` when one is set
        #[arg(long = "addr")]
        address: Option<String>,
        /// Use 10-bit device addressing (allows addresses 0..0x3ff)
        #[arg(long)]
        addr10: bool,
        /// Register to read
        #[arg(value_name = "REG")]
        reg: String,
        /// Bytes to read, 1..512; decimal or `0x` hex
        #[arg(value_name = "SIZE", default_value_t = 1, value_parser = util::parse_count)]
        size: u32,
        /// 2-byte register pointer, MSB first
        #[arg(long)]
        reg16: bool,
        /// I2C rate: 100k, 400k, 1m or 10k-1m (e.g. 250k)
        #[arg(long)]
        rate: Option<String>,
        /// Timeout in ms (or with a unit: 500ms, 2s); 0 uses the 1000 ms default
        #[arg(long, default_value_t = 1000, value_parser = util::parse_i2c_timeout)]
        timeout: u16,
    },

    /// Write device registers
    #[command(name = "write", after_help = WRITE_REGS_EXAMPLES)]
    WriteRegs {
        /// I2C channel, 0-3; default: session/config (0)
        #[arg(long = "ch")]
        channel: Option<u32>,
        /// Target device address; defaults to the shell's `addr` when one is set
        #[arg(long = "addr")]
        address: Option<String>,
        /// Use 10-bit device addressing (allows addresses 0..0x3ff)
        #[arg(long)]
        addr10: bool,
        /// Register to write
        #[arg(value_name = "REG")]
        reg: String,
        /// Hex bytes to write, 1..502; separate bytes with spaces or combine them, and each may carry `0x`
        #[arg(value_name = "DATA", num_args = 1..)]
        data: Vec<String>,
        /// 2-byte register pointer, MSB first
        #[arg(long)]
        reg16: bool,
        /// I2C rate: 100k, 400k, 1m or 10k-1m (e.g. 250k)
        #[arg(long)]
        rate: Option<String>,
        /// Timeout in ms (or with a unit: 500ms, 2s); 0 uses the 1000 ms default
        #[arg(long, default_value_t = 1000, value_parser = util::parse_i2c_timeout)]
        timeout: u16,
    },

    /// Load a register map and set up its slave channel
    #[command(name = "map", after_help = MAP_EXAMPLES)]
    Map {
        /// Register map TOML file
        #[arg(value_name = "FILE")]
        file: std::path::PathBuf,
    },

    /// Configure a slave or access its buffers
    #[command(name = "slave", after_help = SLAVE_EXAMPLES)]
    Slave {
        /// I2C channel, 0-3; default: session/config (0)
        #[arg(long = "ch")]
        channel: Option<u32>,
        /// Action: configure, read, write, push or pop
        #[arg(value_enum, value_name = "ACTION")]
        action: SlaveAction,
        /// Mode: raw, mailbox or register; push/pop use mailbox
        #[arg(long = "logic", value_parser = slave_mode_parser())]
        slave_mode: Option<u8>,
        /// Address, hex data or byte count, depending on ACTION
        #[arg(value_name = "VALUE")]
        value: Option<String>,
        /// Register-mode slave uses 16-bit register pointers
        #[arg(long)]
        reg16: bool,
        /// Register-mode slave uses 16-bit data words
        #[arg(long)]
        data16: bool,
        /// Register-mode slave words are big-endian
        #[arg(long)]
        big_endian: bool,
        /// I2C rate: 100k, 400k, 1m or 10k-1m (e.g. 250k); the channel's current one when left out
        #[arg(long)]
        rate: Option<String>,
        /// Timeout in ms (or with a unit: 500ms, 2s), 0..60000; omitted keeps current
        #[arg(long, value_parser = util::parse_i2c_timeout)]
        timeout: Option<u16>,
    },

    /// Reset a channel and clear its config
    #[command(name = "reset", after_help = RESET_EXAMPLES)]
    I2cReset {
        /// I2C channel, 0-3; default: session/config (0)
        #[arg(long = "ch")]
        channel: Option<u32>,
    },

    /// Abort an I2C transfer
    #[command(name = "abort", after_help = ABORT_EXAMPLES)]
    I2cAbort {
        /// I2C channel, 0-3; default: session/config (0)
        #[arg(long = "ch")]
        channel: Option<u32>,
    },

    /// Send and receive SPI data
    #[command(name = "spi", after_help = SPI_EXAMPLES)]
    Spi {
        /// Hex bytes to clock out, at most 504
        #[arg(long)]
        tx: Option<String>,
        /// Bytes to clock in, 0..512; decimal or `0x` hex
        #[arg(long, default_value_t = 0, value_parser = util::parse_count)]
        rx: u32,
        /// Clock: 50000..40000000 Hz, with an optional k / m suffix (e.g. 50k, 10M)
        #[arg(long, default_value = "1000000")]
        hz: String,
        /// Bits per word, 1..32
        #[arg(long, default_value_t = 8)]
        bits: u32,
        /// Clock polarity, 0 or 1
        #[arg(long, default_value_t = 0)]
        cpol: u8,
        /// Clock phase, 0 or 1
        #[arg(long, default_value_t = 0)]
        cpha: u8,
        /// Least significant bit first
        #[arg(long)]
        lsb: bool,
        /// Chip select is active high
        #[arg(long)]
        cs_high: bool,
        /// Whole-transaction budget in ms (or with a unit: 500ms, 2s), 1..60000; must cover the wire time
        #[arg(long, default_value_t = 1000, value_parser = util::parse_timeout_ms)]
        timeout: u32,
    },

    /// Send SPI words without reading back
    #[command(name = "spitx", after_help = SPITX_EXAMPLES)]
    SpiTxWords {
        /// Hex bytes to send, big-endian per word
        #[arg(long)]
        tx: String,
        /// Bits per word: 8, 16 or 32
        #[arg(long, default_value_t = 16)]
        bits: u32,
        /// Clock: 50000..40000000 Hz, with an optional k / m suffix (e.g. 50k, 10M)
        #[arg(long, default_value = "1000000")]
        hz: String,
        /// Clock polarity, 0 or 1
        #[arg(long, default_value_t = 0)]
        cpol: u8,
        /// Clock phase, 0 or 1
        #[arg(long, default_value_t = 0)]
        cpha: u8,
        /// Least significant bit first
        #[arg(long)]
        lsb: bool,
        /// Chip select is active high
        #[arg(long)]
        cs_high: bool,
        /// Whole-transaction budget in ms (or with a unit: 500ms, 2s), 1..60000; must cover the wire time
        #[arg(long, default_value_t = 1000, value_parser = util::parse_timeout_ms)]
        timeout: u32,
    },

    /// Show long-send status
    #[command(name = "spist", after_help = SPIST_EXAMPLES)]
    SpiStatus,

    /// Stop a long send or transfer
    #[command(name = "spistop", after_help = SPISTOP_EXAMPLES)]
    SpiAbort,

    /// Send a vendor request: `raw IFACE CMD [HEX]`
    #[command(name = "raw", after_help = RAW_EXAMPLES)]
    Raw {
        /// USB interface: 0-3 = I2C channel, 4 = SPI, 5 = maintenance
        #[arg(value_name = "IFACE")]
        interface: u32,
        /// Vendor command, 0..255
        #[arg(value_name = "CMD")]
        command: String,
        /// Hex request payload, at most 512 bytes
        #[arg(value_name = "HEX")]
        payload: Option<String>,
    },

    /// Repeat a read-only command
    #[command(name = "watch", after_help = WATCH_EXAMPLES)]
    Watch {
        /// Time between two samples; typed after the command, it is read there as well
        #[arg(long, value_parser = util::parse_duration, value_name = "DURATION")]
        interval: Option<Duration>,
        /// Stop after this many samples; typed after the command, it is read there as well
        #[arg(long, value_name = "N")]
        count: Option<u64>,
        /// The command to repeat with its own options, then `--interval DURATION` and `--count N` where they are usually typed
        #[arg(trailing_var_arg = true, required = true, value_name = "COMMAND")]
        rest: Vec<String>,
    },
}

#[derive(Clone, Subcommand)]
pub enum ConfigCommands {
    /// Show the active configuration and resolved defaults
    #[command(name = "show")]
    Show,
}

/// Map a device error to exit code 1, printing the verified hints.
fn dev<T>(r: Result<T, Error>, context: &str) -> CmdResult<T> {
    r.map_err(|e| {
        util::report_device_error(&e, context);
        1
    })
}

pub(crate) fn bad_arg(msg: String) -> i32 {
    ui::error(&format!("invalid argument: {msg}"));
    2
}

fn int(s: &str) -> CmdResult<u64> {
    util::parse_int(s).map_err(bad_arg)
}

fn hex(s: &str) -> CmdResult<Vec<u8>> {
    util::parse_hex(s).map_err(bad_arg)
}

fn config_rows(ctx: &Ctx, config_path: Option<&Path>) -> Vec<util::Row> {
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] config_rows: channel={} mode={} bus_hz={} result=start",
        ctx.channel, ctx.mode, ctx.bus_hz
    );
    let serial = ctx
        .serial
        .as_deref()
        .map_or_else(|| "auto (first adapter)".to_string(), ui::serial_hint);
    let rows = vec![
        (
            "Config file",
            config_path.map_or_else(
                || "(not found; using built-in defaults)".to_string(),
                |path| path.display().to_string(),
            ),
        ),
        (
            "Profile",
            ctx.profile.as_deref().unwrap_or("(none)").to_string(),
        ),
        ("Adapter", serial),
        (
            "I2C",
            format!(
                "channel={} rate={}{}",
                ctx.channel,
                crate::shell::rate_label(ctx.mode, ctx.bus_hz),
                // The session's device, when one is chosen.
                ctx.addr
                    .map_or_else(String::new, |addr| format!(" addr=0x{addr:02X}"))
            ),
        ),
    ];
    #[cfg(debug_assertions)]
    eprintln!("[debug] config_rows: rows={} result=ok", rows.len());
    rows
}

/// The channel a command acts on: its own `--ch`, else the session's.
fn channel_of(channel: Option<u32>, ctx: &Ctx) -> CmdResult<u32> {
    let channel = channel.unwrap_or(ctx.channel);
    if channel > 3 {
        return Err(bad_arg(format!("channel must be 0..3, got {channel}")));
    }
    Ok(channel)
}

/// The address a master command talks to: its own `--addr`, else the
/// session's `addr`.
fn addr_of(address: Option<&str>, ctx: &Ctx) -> CmdResult<u64> {
    match address {
        Some(address) => {
            let value = int(address)?;
            // `42` is 0x2A: datasheets give I2C addresses in hex.
            if let Some(hint) = util::decimal_address_hint(address, value) {
                #[cfg(debug_assertions)]
                eprintln!(
                    "[debug] addr_of: typed={address} value=0x{value:02X} result=decimal-hinted"
                );
                ui::hint(&hint);
            }
            Ok(value)
        }
        None => ctx.addr.ok_or_else(|| {
            #[cfg(debug_assertions)]
            eprintln!("[debug] addr_of: explicit=false configured=false result=missing-address");
            bad_arg(
                "no device address is set; pass `--addr ADDRESS` (in the shell, run `scan`; if several answer, choose with `addr ADDRESS`)".into(),
            )
        }),
    }
}

/// Rate of one I2C command: its `--rate`, else the session's.
fn rate_args(rate: Option<String>, ctx: &Ctx) -> CmdResult<(u8, u32)> {
    if let Some(rate) = rate {
        let result = util::parse_rate(&rate).map_err(bad_arg)?;
        #[cfg(debug_assertions)]
        eprintln!("[debug] rate_args: rate={rate} parsed={result:?} result=ok");
        return Ok(result);
    }
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] rate_args: source=session mode={} bus_hz={} result=ok",
        ctx.mode, ctx.bus_hz
    );
    Ok((ctx.mode, ctx.bus_hz))
}

fn effective_rate_hz(mode: u8, bus_hz: u32) -> u32 {
    match mode {
        0 => 100_000,
        1 => 400_000,
        2 => 1_000_000,
        _ => bus_hz,
    }
}

fn map_access(ctx: &Ctx, channel: u32, address: u64) -> Option<&regmap::RegMap> {
    let active = ctx.active_regmap.as_ref()?;
    (active.master_channel == channel
        && active.serial == ctx.serial
        && u64::from(active.map.slave.address) == address)
        .then_some(&active.map)
}

fn check_map_access(
    ctx: &Ctx,
    target: (u32, u64),
    reg: u64,
    len: usize,
    write: bool,
    reg16: bool,
    rate: (u8, u32),
) -> CmdResult<()> {
    let (channel, address) = target;
    let (mode, bus_hz) = rate;
    let Some(map) = map_access(ctx, channel, address) else {
        #[cfg(debug_assertions)]
        eprintln!(
            "[debug] check_map_access: channel={channel} address=0x{address:X} reg=0x{reg:X} len={len} write={write} map=none result=ok"
        );
        return Ok(());
    };
    if reg16 {
        #[cfg(debug_assertions)]
        eprintln!("[debug] check_map_access: reg16=true result=error");
        return Err(bad_arg(
            "this loaded map uses 8-bit register addresses".into(),
        ));
    }
    let effective_hz = effective_rate_hz(mode, bus_hz);
    if effective_hz > map.slave.max_rate_hz {
        #[cfg(debug_assertions)]
        eprintln!(
            "[debug] check_map_access: bus_hz={effective_hz} max_rate_hz={} result=error",
            map.slave.max_rate_hz
        );
        return Err(bad_arg(format!(
            "bus rate {effective_hz} Hz exceeds map maximum {} Hz",
            map.slave.max_rate_hz
        )));
    }
    let result = map.check_access(reg, len, write);
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] check_map_access: channel={channel} address=0x{address:X} reg=0x{reg:X} len={len} write={write} result={}",
        if result.is_ok() { "ok" } else { "error" }
    );
    result.map_err(bad_arg)
}

fn partial_map_load(channel: u32, code: i32) -> i32 {
    #[cfg(debug_assertions)]
    eprintln!("[debug] partial_map_load: channel={channel} result=error code={code}");
    ui::hint(&format!(
        "channel {channel} may have changed; check `info --iic {channel}`, then retry `map FILE` or run `reset --ch {channel}`"
    ));
    code
}

fn load_regmap(map: &regmap::RegMap, ctx: &Ctx) -> CmdResult<()> {
    let master_channel = ctx.channel;
    let slave_channel = map.slave.channel;
    if master_channel == slave_channel {
        return Err(bad_arg(format!(
            "map slave channel {slave_channel} is also the active master channel; switch with `ch` first"
        )));
    }
    let (mode, bus_hz) = rate_args(None, ctx)?;
    let effective_hz = effective_rate_hz(mode, bus_hz);
    if effective_hz > map.slave.max_rate_hz {
        return Err(bad_arg(format!(
            "session rate {effective_hz} Hz exceeds map maximum {} Hz; lower it with `rate`",
            map.slave.max_rate_hz
        )));
    }
    let (slave_rate_mode, slave_bus_hz) =
        util::parse_rate(&map.slave.max_rate_hz.to_string()).map_err(bad_arg)?;
    let address = u64::from(map.slave.address);
    check_i2c_args(master_channel, address, bus_hz, mode, false)?;
    let d = open_device(ctx)?;
    ensure_master(&d, master_channel, "map")?;
    dev(d.set_usb_timeout(usb_timeout_ms(1000)), "USB timeout")?;
    let slave_mode = 2;
    dev(
        d.i2c_configure(
            slave_channel,
            &I2cConfig {
                role: 1,
                mode: slave_rate_mode,
                bus_hz: if slave_rate_mode == 3 {
                    slave_bus_hz
                } else {
                    100_000
                },
                slave_addr: map.slave.address,
                timeout_ms: 1000,
                slave_mode,
                reg_addr_16bit: 0,
                ..Default::default()
            },
        ),
        "register map configure",
    )
    .map_err(|code| partial_map_load(slave_channel, code))?;
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] load_regmap: master={master_channel} slave={slave_channel} address=0x{address:02X} master_rate={effective_hz} slave_max_rate={slave_bus_hz} result=configured"
    );
    let mut status = Vec::new();
    for _ in 0..20 {
        status = dev(d.status(slave_channel), "status")
            .map_err(|code| partial_map_load(slave_channel, code))?;
        if slave_is(&status, map.slave.address, slave_mode, Some(8))
            && slave_speed_is(&status, slave_rate_mode, 1000, slave_bus_hz)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !slave_is(&status, map.slave.address, slave_mode, Some(8))
        || !slave_speed_is(&status, slave_rate_mode, 1000, slave_bus_hz)
    {
        ui::error(&format!(
            "channel {slave_channel} did not enter register mode at address 0x{address:02X}"
        ));
        return Err(partial_map_load(slave_channel, 1));
    }
    dev(
        d.i2c_configure(
            master_channel,
            &master_cfg(address, bus_hz, mode, 1000, false),
        ),
        "master configure",
    )
    .map_err(|code| partial_map_load(slave_channel, code))?;
    debug_assert_eq!(map.image.len(), 256);
    let mut tx = Vec::with_capacity(257);
    tx.push(0);
    tx.extend_from_slice(&map.image);
    let result = d.i2c_transfer(master_channel, address as u32, &tx, 0, false);
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] load_regmap: master={master_channel} slave={slave_channel} initialized_bytes={} result={}",
        map.image.len(),
        if result.is_ok() { "ok" } else { "error" }
    );
    dev(result, "register map initialize").map_err(|code| partial_map_load(slave_channel, code))?;
    let (readback, _) = dev(
        d.i2c_transfer(master_channel, address as u32, &[0], 256, false),
        "register map verify",
    )
    .map_err(|code| partial_map_load(slave_channel, code))?;
    if readback != map.image {
        let index = readback
            .iter()
            .zip(&map.image)
            .position(|(actual, expected)| actual != expected)
            .unwrap_or(readback.len().min(map.image.len()));
        let expected = map
            .image
            .get(index)
            .map_or_else(|| "end".to_string(), |byte| format!("0x{byte:02X}"));
        let actual = readback
            .get(index)
            .map_or_else(|| "missing".to_string(), |byte| format!("0x{byte:02X}"));
        #[cfg(debug_assertions)]
        eprintln!(
            "[debug] load_regmap: verify address=0x{index:02X} expected={expected} actual={actual} result=error"
        );
        ui::error(&format!(
            "register map differs at 0x{index:02X}: expected {expected}, got {actual}"
        ));
        return Err(partial_map_load(slave_channel, 1));
    }
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] load_regmap: verify bytes={} result=ok",
        readback.len()
    );
    if ui::capturing() {
        ui::result_json(&[
            ("map", json!(map.path.display().to_string())),
            ("address", json!(format!("0x{address:02X}"))),
            ("slave_channel", json!(slave_channel)),
            ("initialized_bytes", json!(map.image.len())),
            ("verified_bytes", json!(readback.len())),
        ]);
    } else {
        ui::result_line(&format!(
            "loaded {}  ch{slave_channel} @0x{address:02X}  {} bytes verified",
            map.path.display(),
            readback.len()
        ));
    }
    Ok(())
}

/// The USB request deadline for a command whose `--timeout` is `ms`: the
/// SDK bounds each request by it, and the firmware's wait must end first.
/// With the 3000 ms default a stuck bus reported a USB timeout and
/// `completion_unknown` after 3 s, whatever `--timeout` said.
fn usb_timeout_ms(ms: u32) -> u32 {
    (ms + 1500).max(3000)
}

/// Say what a write of `BIG_WRITE` bytes or more did on hardware. A hint:
/// other devices take such a write, and which ones is not known.
fn big_write_hint(tx: &[u8]) {
    if tx.len() >= BIG_WRITE {
        #[cfg(debug_assertions)]
        eprintln!("[debug] big_write_hint: {} B, said", tx.len());
        ui::hint(BIG_WRITE_HINT);
    }
}

/// Open the adapter. A failure is reported the way espflash reports a
/// missing serial port: what went wrong, and what to do next.
fn open_device(ctx: &Ctx) -> CmdResult<Device> {
    match Device::open(ctx.serial.as_deref(), ALL_INTERFACES, 3000) {
        Ok(device) => Ok(device),
        Err(e) => {
            util::report_open_error(&e, ctx.serial.as_deref());
            Err(1)
        }
    }
}

/// Master commands must not reconfigure a channel that is an initialized
/// slave. The firmware rejects that (BAD_STATE) but leaves the slave wedged:
/// it stops acknowledging, later transactions time out, and the bus stays
/// stuck until the channel is reset or reconfigured (seen on hardware, and
/// reproducible every time). Refuse before any configure goes out.
fn ensure_master(d: &Device, channel: u32, command: &str) -> CmdResult<()> {
    let st = dev(d.status(channel), "status")?;
    if st.len() < 32 {
        ui::error(&format!(
            "channel {channel} returned a short status reply ({} bytes)",
            st.len()
        ));
        return Err(1);
    }
    // role at 0, initialized at 3, slave_addr (u16) at 8.
    if st[0] == 1 && st[3] != 0 {
        let addr = u16::from_le_bytes([st[8], st[9]]);
        ui::error(&format!(
            "channel {channel} is configured as an I2C slave (addr 0x{addr:02X}); `{command}` needs it as a master"
        ));
        ui::hint(&format!(
            "free it with `reset --ch {channel}`, or use --ch to pick another channel"
        ));
        return Err(1);
    }
    Ok(())
}

/// Entry checks shared by the I2C master commands (parity with server.py
/// _check_i2c_args). The u16 timeout is range-checked by clap itself.
fn check_i2c_args(
    channel: u32,
    address: u64,
    bus_hz: u32,
    mode: u8,
    addr10: bool,
) -> CmdResult<()> {
    if channel > 3 {
        return Err(bad_arg(format!("channel must be 0..3, got {channel}")));
    }
    let (bits, limit) = if addr10 { (10, 1023) } else { (7, 127) };
    if address > limit {
        let code = bad_arg(format!(
            "address must be 0..{limit} with {bits}-bit addressing, got {address:#x}"
        ));
        if let Some(hint) = util::address_hint(address, addr10) {
            ui::hint(&hint);
        }
        return Err(code);
    }
    if mode > 3 {
        return Err(bad_arg(format!("mode must be 0..3, got {mode}")));
    }
    if mode == 3 && !(10_000..=1_000_000).contains(&bus_hz) {
        return Err(bad_arg(format!(
            "bus_hz must be 10000..1000000 in custom mode (mode=3), got {bus_hz}"
        )));
    }
    Ok(())
}

/// Master channel config for one transaction.
fn master_cfg(address: u64, bus_hz: u32, mode: u8, timeout_ms: u16, addr10: bool) -> I2cConfig {
    I2cConfig {
        bus_hz,
        slave_addr: address as u16,
        timeout_ms,
        mode,
        addr_10bit: u8::from(addr10),
        ..Default::default()
    }
}

/// Register pointer phase: one byte, or two bytes MSB-first with reg16.
fn pointer(reg: u64, reg16: bool) -> CmdResult<Vec<u8>> {
    let limit = if reg16 { 0xFFFF } else { 0xFF };
    if reg > limit {
        return Err(bad_arg(format!(
            "reg must be 0..0x{limit:X}{}",
            if reg16 { " with --reg16" } else { "" }
        )));
    }
    Ok(if reg16 {
        vec![(reg >> 8) as u8, reg as u8]
    } else {
        vec![reg as u8]
    })
}

/// Entry checks shared by the SPI commands (parity with server.py
/// _check_spi_args, SDK Guide section 6).
fn check_spi_args(hz: u32, timeout: u32, cpol: u8, cpha: u8) -> CmdResult<()> {
    if !(50_000..=40_000_000).contains(&hz) {
        return Err(bad_arg(format!("hz must be 50000..40000000, got {hz}")));
    }
    if !(1..=60_000).contains(&timeout) {
        return Err(bad_arg(format!("timeout must be 1..60000, got {timeout}")));
    }
    if cpol > 1 || cpha > 1 {
        return Err(bad_arg(format!(
            "cpol and cpha must each be 0 or 1, got cpol={cpol}, cpha={cpha}"
        )));
    }
    Ok(())
}

/// Bus config shared by both SPI transfer commands.
fn spi_cfg(
    hz: u32,
    bits: u32,
    cpol: u8,
    cpha: u8,
    lsb: bool,
    cs_high: bool,
    timeout: u32,
) -> SpiConfig {
    SpiConfig {
        data_bits: bits,
        sclk_hz: hz,
        timeout_ms: timeout,
        cpol,
        cpha,
        lsb_first: u8::from(lsb),
        cs_active_high: u8::from(cs_high),
        ..Default::default()
    }
}

/// GET_STATUS says the channel is an initialized slave with this address and
/// logic mode. Layout: role at 0, initialized at 3, slave_addr (u16) at 8,
/// slave_logic_mode at 20, reg_addr_width at 21. `reg_width` is checked only
/// for a register-mode slave.
fn slave_is(st: &[u8], addr: u16, logic: u8, reg_width: Option<u8>) -> bool {
    st.len() >= 32
        && st[0] == 1
        && st[3] != 0
        && u16::from_le_bytes([st[8], st[9]]) == addr
        && st[20] == logic
        && reg_width.is_none_or(|width| st[21] == width)
}

/// GET_STATUS reports the requested speed: mode at 1, bus_hz (u32) at 4,
/// timeout_ms (u16) at 10. bus_hz is the configured value only in custom
/// mode; the presets report their fixed rate.
fn slave_speed_is(st: &[u8], mode: u8, timeout_ms: u16, bus_hz: u32) -> bool {
    st.len() >= 32
        && st[1] == mode
        && u16::from_le_bytes([st[10], st[11]]) == timeout_ms
        && (mode != 3 || u32::from_le_bytes([st[4], st[5], st[6], st[7]]) == bus_hz)
}

/// Rows of one `info --verbose` query. A failed query becomes an
/// `Unavailable` row, so the rest of the block still shows.
fn part(rows: Result<Vec<util::Row>, String>, ok: &mut bool) -> Vec<util::Row> {
    match rows {
        Ok(rows) => rows,
        Err(message) => {
            *ok = false;
            vec![("Unavailable", message)]
        }
    }
}

/// A channel's status as a titled block. Returns false when the reply could
/// not be decoded.
fn status_block(title: &str, raw: &[u8]) -> bool {
    match util::status_rows(raw) {
        Ok((rows, errors)) => {
            ui::block(Some(title), &rows);
            if errors > 0 {
                ui::line(
                    "Errors include NACKs: each address that does not acknowledge during a scan adds one.",
                );
            }
            true
        }
        Err(message) => {
            ui::error(&message);
            false
        }
    }
}

fn info_status(d: &Device, channel: u32, include_vcc: bool, ok: &mut bool) {
    #[cfg(debug_assertions)]
    eprintln!("[debug] info_status: channel={channel} include_vcc={include_vcc} result=start");
    match d.status(channel) {
        Ok(status) => *ok &= status_block(&format!("I2C channel {channel} status"), &status),
        Err(error) => {
            *ok = false;
            ui::problem(&format!(
                "I2C channel {channel} status: unavailable ({error})"
            ));
        }
    }
    if include_vcc {
        match d
            .request(channel, 0x1F, &[])
            .map_err(|error| error.to_string())
            .and_then(|raw| util::vcc_rows(&raw))
        {
            Ok(rows) => {
                ui::line("");
                ui::block(Some("VCC"), &rows);
            }
            Err(message) => {
                *ok = false;
                ui::problem(&format!("VCC: {message}"));
            }
        }
    }
    #[cfg(debug_assertions)]
    eprintln!("[debug] info_status: channel={channel} include_vcc={include_vcc} result={ok}");
}

/// `<hex_key>=... <size_key>=...`, plus an xxd-style dump from four bytes,
/// so each byte can be matched to its register.
fn print_data(hex_key: &str, size_key: &str, data: &[u8], base: u32) {
    ui::result_json(&[
        (hex_key, json!(util::to_hex(data))),
        (size_key, json!(data.len())),
    ]);
    if data.len() >= 4 {
        ui::hexdump(base, data);
    }
}

/// What the last scan found, for the shell to offer after `addr` and
/// `--addr`.
static LAST_SCAN: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// The addresses of the last scan.
pub fn last_scan() -> Vec<u8> {
    LAST_SCAN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// The addresses of the last scan, as `0x42`.
pub fn last_scan_addresses() -> Vec<String> {
    last_scan()
        .iter()
        .map(|address| format!("0x{address:02X}"))
        .collect()
}

/// The four channels and the pull-up supply as the user meets them:
/// `2 slave 0x42` for a channel that is an initialized slave, `0 master`
/// for any other (the master commands take it as one), `on, 3096 mV` for
/// the rail. What cannot be read says `unknown`.
fn overview_parts(d: &Device) -> Vec<String> {
    let read = |query: Result<Vec<u8>, Error>| query.map_err(|error| error.to_string());
    let mut parts: Vec<String> = (0..4)
        .map(|channel| {
            let role = read(d.status(channel)).and_then(|raw| util::channel_summary(&raw));
            format!(
                "{channel} {}",
                role.unwrap_or_else(|_| "unknown".to_string())
            )
        })
        .collect();
    let vcc = read(d.request(0, 0x1F, &[])).and_then(|raw| util::vcc_summary(&raw));
    parts.push(vcc.unwrap_or_else(|_| "unknown".to_string()));
    parts
}

/// `overview_parts` on one line, for `info`.
fn overview(parts: &[String]) -> String {
    let mut lines: Vec<String> = parts[..4]
        .iter()
        .map(|part| format!("iic {part}"))
        .collect();
    lines.push(format!("vcc {}", parts[4]));
    lines.join("  ")
}

pub fn run(cmd: Commands, ctx: &Ctx) -> CmdResult<()> {
    match cmd {
        Commands::Completions { shell } => {
            generate_completions(shell);
        }
        // `show` is all there is to do, so `config` alone is enough.
        Commands::Config { .. } => {
            ui::block(
                Some("Configuration"),
                &config_rows(ctx, config::in_effect()),
            );
        }
        Commands::Enumerate => {
            let list = dev(Device::enumerate(), "list")?;
            if list.is_empty() {
                ui::result_line("No SI104 adapters found.");
            }
            // One line per adapter, each column as wide as its widest value
            // (espflash's `list-ports`). libusb reports no serial number for
            // an adapter another program has open (seen on Windows).
            let serials: Vec<String> = list
                .iter()
                .map(|u| {
                    if u.serial.is_empty() {
                        "(serial unavailable)".to_string()
                    } else {
                        u.serial.clone()
                    }
                })
                .collect();
            let serial_width = serials.iter().map(String::len).max().unwrap_or(0) + 2;
            // The document has them as records; the lines below are laid
            // out in columns.
            ui::record(
                "adapters",
                Value::Array(
                    list.iter()
                        .map(|u| {
                            json!({
                                // No serial number when another program has the adapter open.
                                "serial": (!u.serial.is_empty()).then(|| u.serial.clone()),
                                "vid": format!("{:04X}", u.vid),
                                "pid": format!("{:04X}", u.pid),
                                "bus": u.bus,
                                "device": u.address,
                            })
                        })
                        .collect(),
                ),
            );
            for (u, serial) in list.iter().zip(&serials) {
                ui::result_line(&format!(
                    "{serial: <serial_width$}{:04X}:{:04X}  bus {}  device {}",
                    u.vid, u.pid, u.bus, u.address
                ));
            }
        }

        Commands::Info { channel, verbose } => {
            let focused = channel.is_some();
            let channel = channel_of(channel, ctx)?;
            let d = open_device(ctx)?;
            if focused {
                #[cfg(debug_assertions)]
                eprintln!("[debug] run::info: channel={channel} focused=true result=start");
                let mut ok = true;
                info_status(&d, channel, false, &mut ok);
                #[cfg(debug_assertions)]
                eprintln!("[debug] run::info: channel={channel} focused=true result={ok}");
                return if ok { Ok(()) } else { Err(1) };
            }
            let identity = d.info(4);
            let version = d.version(4);
            // x.y.z of the protocol bytes; None when the query failed.
            let protocol = match &version {
                Ok(v) if v.len() >= 3 => Some(format!("{}.{}.{}", v[0], v[1], v[2])),
                _ => None,
            };
            if !verbose {
                let i = dev(identity, "info")?;
                // probe-rs `info`: one line, and point at --verbose. Under
                // it, what the user usually wants to know first.
                let parts = overview_parts(&d);
                let (model, protocol) = (
                    model_name(i.model),
                    protocol.as_deref().unwrap_or("unknown"),
                );
                ui::result_line(&format!("Detected adapter: {model}, protocol {protocol}"));
                ui::result_line(&overview(&parts));
                ui::line("For more detailed information, run with the --verbose flag.");
                ui::record("model", json!(model));
                ui::record("protocol", json!(protocol));
                ui::record("channels", json!(parts[..4]));
                ui::record("vcc", json!(parts[4]));
            } else {
                // Every query degrades on its own (parity with the MCP
                // device_info).
                let mut ok = true;
                let mut adapter: Vec<util::Row> = match identity {
                    Ok(i) => vec![
                        ("Serial number", i.serial.clone()),
                        ("Model", model_name(i.model)),
                        ("Firmware version", i.firmware_version.to_string()),
                        ("UUID", util::to_hex(&i.uuid)),
                    ],
                    Err(e) => {
                        ok = false;
                        vec![("Unavailable", e.to_string())]
                    }
                };
                let protocol_row = match (&version, &protocol) {
                    (Ok(v), Some(p)) => ("Protocol", format!("{p} ({})", util::to_hex(v))),
                    _ => {
                        ok = false;
                        ("Protocol", "unavailable".to_string())
                    }
                };
                adapter.insert(3, protocol_row);
                ui::line("");
                ui::block(Some("Adapter"), &adapter);
                ui::line("");
                match d.runtime(4) {
                    Ok(raw) if raw.len() % 4 == 0 => {
                        let counters: Vec<u32> = raw
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|word| u32::from_le_bytes(*word))
                            .collect();
                        ui::line("Runtime counters (undocumented; referenced by position):");
                        for (index, row) in counters.chunks(8).enumerate() {
                            let start = index * 8;
                            ui::line(&format!(
                                "  [{:02}..{:02}] {}",
                                start,
                                start + row.len() - 1,
                                row.iter()
                                    .map(u32::to_string)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ));
                        }
                        // The positions are all these have: the document keeps them in order.
                        ui::record("runtime_counters", json!(counters));
                    }
                    Ok(raw) => {
                        ok = false;
                        ui::problem(&format!(
                            "Runtime counters: unavailable (invalid response length: {} bytes)",
                            raw.len()
                        ));
                    }
                    Err(e) => {
                        ok = false;
                        ui::problem(&format!("Runtime counters: unavailable ({e})"));
                    }
                }

                let face =
                    |query: Result<Vec<u8>, Error>,
                     decode: fn(&[u8]) -> Result<Vec<util::Row>, String>| {
                        query
                            .map_err(|e| e.to_string())
                            .and_then(|raw| decode(&raw))
                    };
                ui::line("");
                ui::block(
                    Some("SPI"),
                    &[
                        part(face(d.capabilities(4), util::caps_rows), &mut ok),
                        part(face(d.limits(4), util::limits_rows), &mut ok),
                    ]
                    .concat(),
                );
                ui::line("");
                ui::block(
                    Some(&format!("I2C channel {channel}")),
                    &[
                        part(face(d.capabilities(channel), util::caps_rows), &mut ok),
                        part(face(d.limits(channel), util::limits_rows), &mut ok),
                    ]
                    .concat(),
                );
                ui::line("");
                info_status(&d, channel, true, &mut ok);
                if !ok {
                    return Err(1);
                }
            }
        }

        Commands::Vcc {
            channel,
            on,
            off,
            persist,
        } => {
            let channel = channel_of(channel, ctx)?;
            if persist && !on && !off {
                return Err(bad_arg("--persist requires --on or --off".into()));
            }
            let d = open_device(ctx)?;
            // Without --on or --off the command only reads.
            if on || off {
                let enable = on;
                dev(
                    d.request(channel, 0x1E, &[u8::from(enable), u8::from(persist)]),
                    "vcc set",
                )?;
                // Read back: a command ack alone does not prove the rail changed.
                let raw = dev(d.request(channel, 0x1F, &[]), "vcc query")?;
                if !util::show(None, util::vcc_rows(&raw)) {
                    return Err(1);
                }
                if (raw[0] != 0) != enable {
                    ui::error(&format!(
                        "VCC output does not match the requested state (requested {})",
                        if enable { "on" } else { "off" }
                    ));
                    return Err(1);
                }
                if persist && (raw[1] != 0) != persist {
                    ui::error(&format!(
                        "VCC persistence does not match the requested state (requested {})",
                        if persist { "enabled" } else { "disabled" }
                    ));
                    return Err(1);
                }
            } else {
                let raw = dev(d.request(channel, 0x1F, &[]), "vcc")?;
                if !util::show(None, util::vcc_rows(&raw)) {
                    return Err(1);
                }
            }
        }

        Commands::I2c {
            channel,
            address,
            tx,
            rx,
            rate,
            timeout,
            addr10,
            vcc_mon,
        } => {
            let channel = channel.unwrap_or(ctx.channel);
            let (mode, bus_hz) = rate_args(rate, ctx)?;
            let addr = addr_of(address.as_deref(), ctx)?;
            check_i2c_args(channel, addr, bus_hz, mode, addr10)?;
            let tx = match &tx {
                Some(s) => hex(s)?,
                None => Vec::new(),
            };
            let rx_cap = if vcc_mon { 506 } else { 512 };
            if tx.len() > 504 {
                return Err(bad_arg(format!(
                    "tx is {} bytes; the I2C master write cap is 504",
                    tx.len()
                )));
            }
            if rx > rx_cap {
                return Err(bad_arg(format!(
                    "rx must be 0..{rx_cap} (506 with --vcc-mon), got {rx}"
                )));
            }
            big_write_hint(&tx);
            let d = open_device(ctx)?;
            dev(
                d.set_usb_timeout(usb_timeout_ms(u32::from(timeout))),
                "USB timeout",
            )?;
            ensure_master(&d, channel, "i2c")?;
            dev(
                d.i2c_configure(channel, &master_cfg(addr, bus_hz, mode, timeout, addr10)),
                "i2c configure",
            )?;
            let (data, vcc) = dev(
                d.i2c_transfer(channel, addr as u32, &tx, rx, vcc_mon),
                "i2c transfer",
            )?;
            // A write with nothing to read reports its size; empty rx lines
            // would only say that nothing was read, which the command line
            // already says.
            if !tx.is_empty() && rx == 0 {
                ui::result_json(&[("written_bytes", json!(tx.len()))]);
            } else {
                print_data("rx_hex", "rx_bytes", &data, 0);
            }
            if let Some(v) = vcc {
                ui::line("");
                ui::block(
                    Some("VCC"),
                    &[
                        ("ADC", format!("{} mV", v.adc_mv)),
                        ("Threshold", format!("{} mV", v.threshold_mv)),
                        (
                            "Valid",
                            if v.adc_valid != 0 { "yes" } else { "no" }.to_string(),
                        ),
                        (
                            "Output",
                            if v.output_enabled != 0 { "yes" } else { "no" }.to_string(),
                        ),
                    ],
                );
            }
        }

        Commands::Scan {
            channel,
            first,
            last,
            rate,
        } => {
            let channel = channel.unwrap_or(ctx.channel);
            let (mode, bus_hz) = rate_args(rate, ctx)?;
            let (first, last) = (int(&first)?, int(&last)?);
            if !(0x08..=0x77).contains(&first) || !(0x08..=0x77).contains(&last) || first > last {
                return Err(bad_arg(format!(
                    "address range must satisfy 0x08 <= first <= last <= 0x77, got {first:#x}..{last:#x}"
                )));
            }
            check_i2c_args(channel, first, bus_hz, mode, false)?;
            let (first, last) = (first as u8, last as u8);
            let d = open_device(ctx)?;
            ensure_master(&d, channel, "scan")?;
            dev(
                d.i2c_configure(
                    channel,
                    &master_cfg(first as u64, bus_hz, mode, PROBE_TIMEOUT_MS, false),
                ),
                "scan configure",
            )?;
            let mut found: Vec<u8> = Vec::new();
            for addr in first..=last {
                match d.i2c_transfer(channel, addr as u32, &[], 1, false) {
                    Ok(_) => found.push(addr),
                    // Allowlisted NACK = nobody at this address.
                    Err(e) if util::is_scan_absent(&e) => {}
                    Err(e) => {
                        util::report_device_error(&e, &format!("scan aborted at 0x{addr:02X}"));
                        if !found.is_empty() {
                            let before: Vec<String> =
                                found.iter().map(|a| format!("0x{a:02X}")).collect();
                            ui::record("found_before_abort", json!(before));
                            ui::stderr_line(&format!(
                                "  {}",
                                format!("found before abort: {}", before.join(" ")).dimmed()
                            ));
                        }
                        return Err(1);
                    }
                }
            }
            let addresses: Vec<String> = found.iter().map(|a| format!("0x{a:02X}")).collect();
            *LAST_SCAN
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = found.clone();
            ui::result_json(&[
                ("found", json!(found.len())),
                ("addresses", json!(addresses)),
            ]);
            // Datasheets list 8-bit addresses; name both forms so one is
            // not typed where the other belongs. Shown, not logged: the
            // result line above already has every address.
            for address in &found {
                ui::line(&util::address_forms(*address));
            }
            if found.is_empty() {
                // The result line says what happened; say what was scanned
                // and what to try, so an empty bus does not look like a
                // broken tool.
                ui::hint(&format!(
                    "no I2C device answered on channel {channel} at {} (0x{first:02X}..0x{last:02X}); check the wiring and the pull-ups",
                    util::speed(mode, bus_hz)
                ));
                ui::hint("for loopback, connect a slave channel and run `map FILE`");
            } else if found.len() > 1 && ctx.addr.is_none() {
                #[cfg(debug_assertions)]
                eprintln!(
                    "[debug] run::scan: found={} selected=false result=selection-hint",
                    found.len()
                );
                ui::hint("multiple devices answered; choose with `addr ADDRESS` (shell Tab completes), or pass `--addr ADDRESS` to read/write");
            }
        }

        Commands::ReadRegs {
            channel,
            address,
            addr10,
            reg,
            size,
            reg16,
            rate,
            timeout,
        } => {
            let channel = channel.unwrap_or(ctx.channel);
            let (mode, bus_hz) = rate_args(rate, ctx)?;
            let addr = addr_of(address.as_deref(), ctx)?;
            let reg = int(&reg)?;
            let ptr = pointer(reg, reg16)?;
            check_i2c_args(channel, addr, bus_hz, mode, addr10)?;
            if !(1..=512).contains(&size) {
                return Err(bad_arg(format!("size must be 1..512, got {size}")));
            }
            check_map_access(
                ctx,
                (channel, addr),
                reg,
                size as usize,
                false,
                reg16,
                (mode, bus_hz),
            )?;
            let d = open_device(ctx)?;
            dev(
                d.set_usb_timeout(usb_timeout_ms(u32::from(timeout))),
                "USB timeout",
            )?;
            ensure_master(&d, channel, "read")?;
            dev(
                d.i2c_configure(channel, &master_cfg(addr, bus_hz, mode, timeout, addr10)),
                "configure",
            )?;
            let (data, _) = dev(
                d.i2c_transfer(channel, addr as u32, &ptr, size, false),
                "register read",
            )?;
            print_data("data_hex", "size", &data, reg as u32);
        }

        Commands::WriteRegs {
            channel,
            address,
            addr10,
            reg,
            data,
            reg16,
            rate,
            timeout,
        } => {
            let channel = channel.unwrap_or(ctx.channel);
            let (mode, bus_hz) = rate_args(rate, ctx)?;
            let addr = addr_of(address.as_deref(), ctx)?;
            let reg = int(&reg)?;
            let ptr = pointer(reg, reg16)?;
            // Joined with spaces: each byte may carry its own `0x`.
            let payload = hex(&data.join(" "))?;
            if payload.is_empty() {
                return Err(bad_arg("`write` needs at least one data byte".into()));
            }
            check_i2c_args(channel, addr, bus_hz, mode, addr10)?;
            check_map_access(
                ctx,
                (channel, addr),
                reg,
                payload.len(),
                true,
                reg16,
                (mode, bus_hz),
            )?;
            if ptr.len() + payload.len() > 504 {
                return Err(bad_arg(format!(
                    "pointer ({} B) + data ({} B) exceeds the 504-byte tx cap",
                    ptr.len(),
                    payload.len()
                )));
            }
            let mut tx = ptr;
            tx.extend_from_slice(&payload);
            big_write_hint(&tx);
            let d = open_device(ctx)?;
            dev(
                d.set_usb_timeout(usb_timeout_ms(u32::from(timeout))),
                "USB timeout",
            )?;
            ensure_master(&d, channel, "write")?;
            dev(
                d.i2c_configure(channel, &master_cfg(addr, bus_hz, mode, timeout, addr10)),
                "configure",
            )?;
            let result = d.i2c_transfer(channel, addr as u32, &tx, 0, false);
            #[cfg(debug_assertions)]
            eprintln!(
                "[debug] run::write: channel={channel} address=0x{addr:X} register=0x{} bytes={} result={}",
                reg,
                payload.len(),
                if result.is_ok() { "ok" } else { "error" }
            );
            dev(result, "register write")?;
            ui::result_json(&[("written_bytes", json!(payload.len()))]);
        }

        Commands::Map { file } => {
            #[cfg(debug_assertions)]
            eprintln!("[debug] run::map: file={} result=start", file.display());
            let map = match ctx.pending_regmap.as_ref() {
                Some(map) if map.path == file => map.clone(),
                _ => regmap::RegMap::load(&file).map_err(bad_arg)?,
            };
            let result = load_regmap(&map, ctx);
            #[cfg(debug_assertions)]
            eprintln!(
                "[debug] run::map: file={} result={}",
                file.display(),
                if result.is_ok() { "ok" } else { "error" }
            );
            result?;
        }

        Commands::Slave {
            channel,
            action,
            slave_mode,
            value,
            reg16,
            data16,
            big_endian,
            rate,
            timeout,
        } => {
            let channel_given = channel.is_some();
            let mut channel = channel_of(channel, ctx)?;
            let speed_given = rate.is_some();
            let (mode, bus_hz) = rate_args(rate, ctx)?;
            // Mailbox FIFO commands need mailbox logic. Left out, they mean
            // it; said to be register mode, that is a mistake.
            let slave_mode = match (action, slave_mode) {
                (SlaveAction::Push | SlaveAction::Pop, Some(2)) => {
                    return Err(bad_arg(
                        "push/pop need mailbox mode, not register mode (--logic register or 2)"
                            .into(),
                    ))
                }
                (SlaveAction::Push | SlaveAction::Pop, None | Some(0)) => Some(1),
                (_, given) => given,
            };
            let (slave_addr, payload, size) = match (action, value.as_deref()) {
                (SlaveAction::Configure, Some(address)) => (Some(int(address)?), Vec::new(), 1),
                (SlaveAction::Configure, None) => (None, Vec::new(), 1),
                (SlaveAction::Write | SlaveAction::Push, Some(data)) => {
                    let payload = hex(data)?;
                    if payload.is_empty() || payload.len() > 256 {
                        return Err(bad_arg(format!(
                            "write/push need 1..256 data bytes, got {}",
                            payload.len()
                        )));
                    }
                    (None, payload, 1)
                }
                (SlaveAction::Write | SlaveAction::Push, None) => {
                    return Err(bad_arg("write/push need DATA (hex bytes)".into()))
                }
                (SlaveAction::Read | SlaveAction::Pop, Some(value)) => {
                    let size = util::parse_count(value).map_err(|_| {
                        bad_arg(format!("size must be a number from 1 to 512, got {value}"))
                    })?;
                    if !(1..=512).contains(&size) {
                        return Err(bad_arg(format!("size must be 1..512, got {size}")));
                    }
                    (None, Vec::new(), size)
                }
                (SlaveAction::Read | SlaveAction::Pop, None) => (None, Vec::new(), 1),
            };
            #[cfg(debug_assertions)]
            eprintln!(
                "[debug] run::slave: action={action:?} operand_len={} payload_bytes={} size={size} result=validated",
                value.as_deref().map_or(0, str::len),
                payload.len()
            );
            let d = open_device(ctx)?;
            let mut live = dev(d.status(channel), "status")?;
            // Without --ch, and the session channel a master, the channel
            // meant is the adapter's one slave channel when there is exactly
            // one: a forgotten --ch then goes to the slave all the same.
            // `configure ADDRESS` makes a slave of the session channel itself,
            // so it does not look elsewhere.
            let makes_slave_here = action == SlaveAction::Configure && slave_addr.is_some();
            if !channel_given && !makes_slave_here && !util::channel_is_slave(&live) {
                let mut slaves = Vec::new();
                for other in 0..4 {
                    if other == channel {
                        continue;
                    }
                    let status = dev(d.status(other), "status")?;
                    if util::channel_is_slave(&status) {
                        slaves.push((other, u16::from_le_bytes([status[8], status[9]])));
                    }
                }
                match slaves.as_slice() {
                    [(only, _)] => {
                        #[cfg(debug_assertions)]
                        eprintln!(
                            "[debug] run::slave: session channel {channel} is a master result=using channel {only}, the one slave"
                        );
                        channel = *only;
                        live = dev(d.status(channel), "status")?;
                        ui::note(&format!(
                            "on channel {channel}, the one slave channel on this adapter"
                        ));
                    }
                    _ if !slaves.is_empty() => {
                        let list = slaves
                            .iter()
                            .map(|(channel, address)| format!("{channel} (addr 0x{address:02X})"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        #[cfg(debug_assertions)]
                        eprintln!(
                            "[debug] run::slave: session channel {channel} is a master, slaves={list} result=refused-ambiguous"
                        );
                        ui::error(&format!(
                            "channel {channel} is a master, and the slave channels are {list}"
                        ));
                        ui::hint("name the one you mean with --ch");
                        return Err(2);
                    }
                    _ => {}
                }
            }
            // Firmware keeps channel config across USB sessions while powered.
            // A slave already on the channel keeps whatever the request
            // leaves out (address, logic mode, rate, ...): a plain
            // `slave write` must not move it to the defaults.
            // `configure` applies the request on top of that. The data
            // width flags are not reported by GET_STATUS, so a request for
            // them reconfigures.
            if live.len() < 32 {
                ui::error(&format!(
                    "channel {channel} returned a short status reply ({} bytes)",
                    live.len()
                ));
                return Err(1);
            }
            let u16_at = |i: usize| u16::from_le_bytes([live[i], live[i + 1]]);
            let u32_at =
                |i: usize| u32::from_le_bytes([live[i], live[i + 1], live[i + 2], live[i + 3]]);
            let live_slave = util::channel_is_slave(&live);
            // Only `configure` and `map` make a slave. A data action on a
            // master channel used to set the channel up at a default
            // address, which turned the working master into a slave over a
            // forgotten --ch.
            if !live_slave && action != SlaveAction::Configure {
                let action_name = action
                    .to_possible_value()
                    .map_or_else(String::new, |value| value.get_name().to_string());
                #[cfg(debug_assertions)]
                eprintln!(
                    "[debug] run::slave: channel={channel} action={action:?} result=refused-master-channel"
                );
                ui::error(&format!(
                    "channel {channel} is a master; `slave {action_name}` works on a slave channel"
                ));
                ui::hint(&format!(
                    "name the slave channel with --ch, or make this one a slave with `slave configure ADDRESS --ch {channel}`"
                ));
                return Err(2);
            }
            let slave_addr = match slave_addr {
                Some(address) => address,
                None if live_slave => u64::from(u16_at(8)),
                None => {
                    #[cfg(debug_assertions)]
                    eprintln!("[debug] run::slave: channel={channel} result=refused-no-address");
                    return Err(bad_arg(format!(
                        "channel {channel} is a master; `slave configure` needs the address it answers to: slave configure ADDRESS"
                    )));
                }
            };
            let timeout_given = timeout.is_some();
            // What the request leaves out comes from the channel when it
            // already is a slave (so `configure --rate 100k` only changes the
            // rate), and from the defaults otherwise: a master's status says
            // nothing about the slave it is about to become.
            let slave_mode = slave_mode.unwrap_or(if live_slave { live[20] } else { 0 });
            let timeout = timeout.unwrap_or(if live_slave { u16_at(10) } else { 1000 });
            let (mode, bus_hz) = match (live_slave, speed_given) {
                (true, false) => (live[1], u32_at(4)),
                _ => (mode, bus_hz),
            };
            check_i2c_args(channel, slave_addr, bus_hz, mode, false)?;
            // The register pointer width follows --reg16, else what the
            // channel has when it already is a slave in the same logic
            // mode. A mailbox slave must not inherit a register slave's
            // 16-bit pointers: they would take the first payload byte.
            let reg_width_16 = reg16 || (live_slave && live[20] == slave_mode && live[21] == 16);
            let reg_width = (slave_mode == 2).then_some(if reg_width_16 { 16 } else { 8 });
            // Only what the request says can differ from the channel.
            let differs = u16_at(8) != slave_addr as u16
                || live[20] != slave_mode
                || (slave_mode == 2 && reg16 && live[21] != reg_width.unwrap_or(8))
                || (speed_given && !slave_speed_is(&live, mode, timeout, bus_hz))
                || (timeout_given && u16_at(10) != timeout);
            let reconfigure = action == SlaveAction::Configure || data16 || big_endian || differs;
            if reconfigure {
                dev(
                    d.i2c_configure(
                        channel,
                        &I2cConfig {
                            role: 1,
                            mode,
                            bus_hz: if mode == 3 { bus_hz } else { 100_000 },
                            slave_addr: slave_addr as u16,
                            timeout_ms: timeout,
                            slave_mode,
                            reg_addr_16bit: u8::from(reg_width_16),
                            data_16bit: u8::from(data16),
                            data_big_endian: u8::from(big_endian),
                            ..Default::default()
                        },
                    ),
                    "slave configure",
                )?;
            }
            // A config ack does not mean the slave is up: poll until the
            // channel reports the requested configuration.
            let mut st = Vec::new();
            for _ in 0..20 {
                st = dev(d.status(channel), "status")?;
                if slave_is(&st, slave_addr as u16, slave_mode, reg_width)
                    && slave_speed_is(&st, mode, timeout, bus_hz)
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if !(slave_is(&st, slave_addr as u16, slave_mode, reg_width)
                && slave_speed_is(&st, mode, timeout, bus_hz))
            {
                ui::error(&format!(
                    "channel {channel} did not report the requested configuration (addr 0x{slave_addr:02X}, mode {slave_mode})"
                ));
                ui::line("");
                status_block(&format!("I2C channel {channel}"), &st);
                return Err(1);
            }
            match action {
                SlaveAction::Configure => {}
                SlaveAction::Read => {
                    let data = dev(d.i2c_slave_read(channel, size), "slave read")?;
                    print_data("data_hex", "size", &data, 0);
                    if data.is_empty() {
                        ui::hint(
                            "nothing pending; what a master wrote lands here (a scan or a master read drops it), and a master reads what `slave write` loads",
                        );
                    }
                }
                SlaveAction::Write => {
                    dev(d.i2c_slave_write(channel, &payload), "slave write")?;
                    ui::result_json(&[("written_bytes", json!(payload.len()))]);
                }
                SlaveAction::Push => {
                    dev(d.i2c_mailbox_push(channel, &payload), "mailbox push")?;
                    ui::result_json(&[("pushed_bytes", json!(payload.len()))]);
                }
                SlaveAction::Pop => {
                    let data = dev(d.i2c_mailbox_pop(channel, size), "mailbox pop")?;
                    print_data("data_hex", "size", &data, 0);
                    if data.is_empty() {
                        ui::hint(
                            "the mailbox is empty; a master fills it with a write, whose first byte is the pointer",
                        );
                    }
                }
            }
            // The configuration is shown when this command set it. A data
            // action on a slave that keeps its configuration shows only
            // its data: the block is the same before and after.
            if reconfigure {
                let final_status = dev(d.status(channel), "status")?;
                ui::line("");
                if !status_block(&format!("I2C channel {channel}"), &final_status) {
                    return Err(1);
                }
            }
        }

        Commands::I2cReset { channel } => {
            let channel = channel_of(channel, ctx)?;
            #[cfg(debug_assertions)]
            eprintln!("[debug] run::i2c_reset: channel={channel} result=start");
            let d = open_device(ctx)?;
            dev(d.i2c_reset(channel), "reset")?;
            ui::result_line(&format!("ch{channel} reset"));
            #[cfg(debug_assertions)]
            eprintln!("[debug] run::i2c_reset: channel={channel} result=reset");
        }

        Commands::I2cAbort { channel } => {
            let channel = channel_of(channel, ctx)?;
            #[cfg(debug_assertions)]
            eprintln!("[debug] run::i2c_abort: channel={channel} result=start");
            let d = open_device(ctx)?;
            dev(d.i2c_abort(channel), "abort")?;
            ui::result_line(&format!("ch{channel} aborted"));
            #[cfg(debug_assertions)]
            eprintln!("[debug] run::i2c_abort: channel={channel} result=aborted");
        }

        Commands::Spi {
            tx,
            rx,
            hz,
            bits,
            cpol,
            cpha,
            lsb,
            cs_high,
            timeout,
        } => {
            let hz = util::parse_hz(&hz).map_err(bad_arg)?;
            let tx = match &tx {
                Some(s) => hex(s)?,
                None => Vec::new(),
            };
            if bits == 0 || bits > 32 {
                return Err(bad_arg(format!("bits must be 1..32, got {bits}")));
            }
            // Words wider than a byte need whole words in both directions: a
            // word occupies ceil(bits / 8) bytes on the wire (TM section 7).
            if bits > 8 {
                let step = (bits as usize).div_ceil(8);
                if tx.len() % step != 0 || rx % step as u32 != 0 {
                    return Err(bad_arg(format!(
                        "bits={bits} needs tx bytes and --rx in multiples of {step}"
                    )));
                }
            }
            if tx.len() > 504 {
                return Err(bad_arg(format!(
                    "tx is {} bytes; the SPI transfer cap is 504 (use spitx for more)",
                    tx.len()
                )));
            }
            if rx > 512 {
                return Err(bad_arg(format!("rx must be 0..512, got {rx}")));
            }
            check_spi_args(hz, timeout, cpol, cpha)?;
            let d = open_device(ctx)?;
            dev(d.set_usb_timeout(usb_timeout_ms(timeout)), "USB timeout")?;
            dev(
                d.spi_configure(&spi_cfg(hz, bits, cpol, cpha, lsb, cs_high, timeout)),
                "spi configure",
            )?;
            let data = dev(d.spi_transfer(&tx, rx, 1), "spi transfer")?;
            print_data("rx_hex", "rx_bytes", &data, 0);
        }

        Commands::SpiTxWords {
            tx,
            bits,
            hz,
            cpol,
            cpha,
            lsb,
            cs_high,
            timeout,
        } => {
            let hz = util::parse_hz(&hz).map_err(bad_arg)?;
            if !matches!(bits, 8 | 16 | 32) {
                return Err(bad_arg(format!(
                    "bits must be 8, 16 or 32 for long TX, got {bits}"
                )));
            }
            let tx = hex(&tx)?;
            let step = (bits / 8) as usize;
            if tx.is_empty() || tx.len() % step != 0 {
                return Err(bad_arg(format!(
                    "tx length must be a non-zero multiple of {step}, got {}",
                    tx.len()
                )));
            }
            if tx.len() / step > 1024 {
                return Err(bad_arg(format!(
                    "at most 1024 words per call, got {}",
                    tx.len() / step
                )));
            }
            check_spi_args(hz, timeout, cpol, cpha)?;
            // Words assemble big-endian: first hex byte is the word's MSB.
            let words: Vec<u32> = tx
                .chunks(step)
                .map(|c| c.iter().fold(0u32, |w, b| (w << 8) | *b as u32))
                .collect();
            let d = open_device(ctx)?;
            dev(d.set_usb_timeout(usb_timeout_ms(timeout)), "USB timeout")?;
            dev(
                d.spi_configure(&spi_cfg(hz, bits, cpol, cpha, lsb, cs_high, timeout)),
                "spi configure",
            )?;
            dev(d.spi_tx_words(&words, 1), "spi tx words")?;
            ui::result_json(&[("words", json!(words.len()))]);
            // The SDK uses staged upload only above the direct SPI TX limit.
            ui::result(&[(
                "transfer",
                if tx.len() > 504 { "staged" } else { "direct" }.to_string(),
            )]);
        }

        Commands::SpiStatus => {
            let d = open_device(ctx)?;
            let raw = dev(d.spi_tx_status(), "spi tx_status")?;
            ui::line("");
            if !util::show(Some("Long send"), util::tx_status_rows(&raw)) {
                return Err(1);
            }
            // The record is the adapter's, not this run's: nothing on the bus
            // or in the reply says how old it is.
            ui::line(
                "The adapter keeps this record until it restarts or a long send begins, so it may be from an earlier run.",
            );
        }

        Commands::SpiAbort => {
            let d = open_device(ctx)?;
            dev(d.spi_abort(), "spi abort")?;
            ui::result_dimmed("aborted");
        }

        Commands::Raw {
            interface,
            command,
            payload,
        } => {
            let cmd = int(&command)?;
            if cmd > 255 {
                return Err(bad_arg(format!("command must be 0..255, got {cmd}")));
            }
            // The SDK opens the six functional faces only; a number outside
            // them would surface as a device error.
            if interface > 5 {
                return Err(bad_arg(format!(
                    "interface must be 0..5 (0-3 = I2C channel, 4 = SPI, 5 = maintenance), got {interface}"
                )));
            }
            let payload = match &payload {
                Some(s) => hex(s)?,
                None => Vec::new(),
            };
            if payload.len() > 512 {
                return Err(bad_arg(format!(
                    "payload is {} bytes; the cap is 512",
                    payload.len()
                )));
            }
            #[cfg(debug_assertions)]
            eprintln!(
                "[debug] run::raw: interface={interface} command=0x{cmd:02X} payload_bytes={} result=validated",
                payload.len()
            );
            let d = open_device(ctx)?;
            let reply = dev(d.request(interface, cmd as u8, &payload), "raw request")?;
            print_data("reply_hex", "reply_bytes", &reply, 0);
        }
        Commands::Watch {
            interval,
            count,
            rest,
        } => return watch::run(interval, count, &rest, ctx),
    }
    Ok(())
}

/// Run a command with its output as asked for: text, or with `--json` one
/// document built from what it showed. The exit code is the command's.
/// `watch` prints a document per change itself.
pub fn run_reported(cmd: Commands, ctx: &Ctx, json: bool) -> i32 {
    if !json || matches!(cmd, Commands::Watch { .. }) {
        return run(cmd, ctx).err().unwrap_or(0);
    }
    let (result, captured) = ui::capture(|| run(cmd, ctx));
    let code = result.err().unwrap_or(0);
    let document = ui::document(&captured, code == 0, code);
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] run_reported: groups={} results={} errors={} hints={} exit={code}",
        captured.groups.len(),
        captured.results.len(),
        captured.errors.len(),
        captured.hints.len()
    );
    println!("{document}");
    code
}

fn generate_completions(shell: Shell) {
    print!("{}", completion_script(shell));
}

/// The completion script for `shell`, with the hidden subcommand's
/// candidate lines stripped: clap_complete lists hidden subcommands, and
/// `i2c` should only be offered to whoever types it. The per-command
/// branches stay, so its own options complete as usual.
fn completion_script(shell: Shell) -> String {
    let mut command = Cli::command();
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut command, "si104", &mut script);
    let text = String::from_utf8(script).expect("completion scripts are UTF-8");
    match shell {
        Shell::Bash => text.replace(" i2c ", " "),
        Shell::Zsh => strip_lines(&text, "'i2c:"),
        Shell::Fish => strip_lines(&text, "-a \"i2c\""),
        Shell::PowerShell => strip_lines(&text, "new('i2c',"),
        Shell::Elvish => strip_lines(&text, "cand i2c "),
        // The enum is non-exhaustive; a shell this version does not know
        // gets the script as generated.
        _ => text,
    }
}

fn strip_lines(text: &str, marker: &str) -> String {
    text.lines()
        .filter(|line| !line.contains(marker))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// Where the log of a run goes. A shell typed at a terminal gets a file of
/// its own; one fed from a pipe, which is a script's, writes into the day's
/// file as one-shot commands do, so that any number of them cannot push
/// the typed sessions out of the kept files.
fn log_scope(one_shot: bool, typed: bool) -> journal::Scope {
    if one_shot || !typed {
        journal::Scope::Day
    } else {
        journal::Scope::Session
    }
}

/// The operation log: on for the interactive shell unless `--no-log` is
/// given, and for a one-shot command that asks with `--log` or `--log-file`.
/// A log that cannot be opened only costs a note; it never fails a command.
fn start_journal(cli: &Cli, ctx: &Ctx, typed: bool) {
    // Both targets are appended to: the default file exists and is empty.
    let path = match &cli.log_file {
        Some(file) => Some(file.clone()),
        None if cli.log || (cli.command.is_none() && !cli.no_log) => {
            // A script is automation, like a shell fed from a pipe.
            let scope = log_scope(cli.command.is_some() || cli.script.is_some(), typed);
            match journal::default_path(scope) {
                Ok(path) => Some(path),
                Err(message) => {
                    ui::note(&format!("operation log is off: {message}"));
                    None
                }
            }
        }
        None => None,
    };
    let Some(path) = path else {
        return;
    };
    let settings = [
        (
            "serial",
            ctx.serial.clone().unwrap_or_else(|| "auto".to_string()),
        ),
        (
            "config",
            config::in_effect()
                .map_or_else(|| "(none)".to_string(), |path| path.display().to_string()),
        ),
        (
            "profile",
            ctx.profile.clone().unwrap_or_else(|| "(none)".to_string()),
        ),
    ];
    journal::start(&path, &settings);
}

/// The command line as it was typed, for the log. The logging options
/// themselves are left out: they say nothing about what was done.
fn command_line(args: impl IntoIterator<Item = String>) -> String {
    let mut parts = Vec::new();
    let mut skip_value = false;
    for arg in args {
        if skip_value {
            skip_value = false;
            continue;
        }
        if arg == "--log" || arg == "--no-log" || arg.starts_with("--log-file=") {
            continue;
        }
        if arg == "--log-file" {
            skip_value = true;
            continue;
        }
        if arg.contains(char::is_whitespace) {
            parts.push(format!("{arg:?}"));
        } else {
            parts.push(arg);
        }
    }
    parts.join(" ")
}

/// One line after clap's message, for the mistakes its own tip misleads
/// on. `command` is the first word typed. `shell` says the line went into
/// the interactive shell, where an unknown word is a typo for one of its
/// own commands.
fn argument_hint(command: Option<&str>, error: &clap::Error, shell: bool) -> Option<String> {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    if error.kind() == ErrorKind::InvalidSubcommand {
        return shell.then(|| "type `help` to list the commands".to_string());
    }
    if error.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let invalid = match error.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(arg)) => arg.as_str(),
        _ => return None,
    };
    match (command, invalid) {
        // clap's tip names `--reg16`, which is not what was meant.
        (Some("slave"), "--reg") => Some(
            "the slave command takes no register: put REG after `read` or `write`; a register-mode slave is `--logic register`".to_string(),
        ),
        _ => None,
    }
}

/// Options that are read when the shell starts, refused inside a line of
/// it and inside a `watch` line: the exit code once they are reported.
fn session_only(cli: &Cli, json_output: bool) -> Option<i32> {
    if let Some(profile) = cli.profile.as_deref() {
        ui::report_error(
            "argument",
            "--profile is only read when starting the shell",
            2,
            &[format!("switch this session with `profile {profile}`")],
            json_output,
        );
        return Some(2);
    }
    if cli.log || cli.no_log || cli.log_file.is_some() {
        // Refused, so that the log does not record it as done.
        ui::report_error(
            "argument",
            "logging is chosen when the shell starts: `si104 --no-log`, or `si104 --log-file FILE`",
            2,
            &[],
            json_output,
        );
        return Some(2);
    }
    None
}

/// clap's own report of a line that does not parse. In the shell, without
/// the Usage block and the `try '--help'` line, which speak for the
/// one-shot CLI; the error line and any `tip:` stay.
fn clap_failure(error: clap::Error, command: Option<&str>, shell: bool, json_output: bool) -> i32 {
    use clap::error::ErrorKind;
    // Asking for the help or the version is not a mistake, whatever clap's
    // exit path; anything else is.
    let exit_code = error.exit_code();
    if matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        let _ = error.print();
        return exit_code;
    }
    // clap's first line already says "error: ", which the log adds.
    let message = error.to_string();
    let hints: Vec<String> = argument_hint(command, &error, shell).into_iter().collect();
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] clap_failure: kind={:?} json={json_output} exit={exit_code}",
        error.kind()
    );
    if json_output {
        ui::report_error("usage", &message, exit_code, &hints, true);
    } else {
        journal::error(
            message
                .lines()
                .next()
                .unwrap_or_default()
                .trim_start_matches("error: "),
        );
        if shell {
            let relevant = message
                .lines()
                .take_while(|line| !line.starts_with("Usage:"))
                .collect::<Vec<_>>()
                .join("\n");
            eprintln!("{}", relevant.trim_end());
        } else {
            let _ = error.print();
        }
        for hint in &hints {
            ui::hint(hint);
        }
    }
    exit_code
}

fn main() {
    // Colors and the line `watch` redraws need VT processing. On a classic
    // Windows console nobody turns it on between two prompts.
    #[cfg(windows)]
    let _ = colored::control::set_virtual_terminal(true);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json_requested = args
        .iter()
        .any(|arg| arg == "--json" || arg.starts_with("--json="));
    let command = args.first().map(String::as_str);
    let cli = Cli::try_parse_from(std::iter::once("si104").chain(args.iter().map(String::as_str)))
        .unwrap_or_else(|e| exit(clap_failure(e, command, false, json_requested)));
    if let Some(Commands::Completions { shell }) = cli.command.as_ref() {
        generate_completions(*shell);
        return;
    }
    // clap takes both; which one was meant is not for it to say.
    if cli.script.is_some() && cli.command.is_some() {
        ui::report_error(
            "usage",
            "`--script FILE` runs a file of shell lines and takes no command; put the command in the file",
            2,
            &[],
            cli.json,
        );
        exit(2);
    }
    // Ctrl+C is a flag where a line can run long: the shell, a script and
    // `watch`.
    if cli.command.is_none() || matches!(cli.command, Some(Commands::Watch { .. })) {
        interrupt::install();
    }
    // A shell that reads its lines from a pipe is a script's: it keeps no
    // input history and logs into the day's file.
    let typed = std::io::stdin().is_terminal();
    let (config, config_path) = match config::Config::load() {
        Ok(loaded) => loaded,
        Err(message) => {
            ui::report_error("configuration", &message, 2, &[], cli.json);
            exit(2);
        }
    };
    config::set_in_effect(config_path);
    // Cloned, not moved: `cli` is still read by `start_journal`.
    let profile_name = cli.profile.clone();
    let settings = match config.resolve(profile_name.as_deref()) {
        Ok(settings) => settings,
        Err(message) => {
            ui::report_error("configuration", &message, 2, &[], cli.json);
            exit(2);
        }
    };
    let mut ctx = Ctx {
        serial: cli.serial.clone().or(settings.serial),
        serial_override: cli.serial.clone().map(Some),
        profile: profile_name,
        channel: settings.channel,
        mode: settings.mode,
        bus_hz: settings.bus_hz,
        // The device the configuration names, if any.
        addr: settings.address.map(u64::from),
        role: None,
        json: cli.json,
        active_regmap: None,
        pending_regmap: None,
    };
    start_journal(&cli, &ctx, typed);
    let code = match cli.command {
        Some(cmd) => {
            journal::begin(&command_line(std::env::args().skip(1)), None);
            let code = run_reported(cmd, &ctx, ctx.json);
            if code != 0 {
                journal::exit(code);
            }
            journal::finish();
            // No `^C` of its own: the terminal echoed the Ctrl+C.
            code
        }
        None => match cli.script {
            // No line editor: nothing is typed at a script.
            Some(path) => script::run(&path.display().to_string(), &mut ctx, &config, cli.json),
            None => shell::repl(ctx, config, !cli.no_log && typed),
        },
    };
    exit(code);
}

#[cfg(test)]
mod cli_tests {
    use super::{
        argument_hint, check_i2c_args, check_map_access, command_line, completion_script,
        config_rows, log_scope, master_cfg, partial_map_load, regmap, run, usb_timeout_ms, Cli,
        Commands, Ctx,
    };
    use clap::{CommandFactory, Parser};
    use std::path::Path;

    #[test]
    fn mapped_access_checks_the_pinned_adapter_and_rate() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/slave-register.toml");
        let map = regmap::RegMap::load(&path).unwrap();
        let mut ctx = Ctx {
            serial: Some("SI104TEST".into()),
            active_regmap: Some(regmap::ActiveRegMap {
                map,
                master_channel: 0,
                serial: Some("SI104TEST".into()),
            }),
            ..Ctx::default()
        };
        let (ro, _) = crate::ui::capture(|| {
            check_map_access(&ctx, (0, 0x42), 0x10, 1, true, false, (0, 100_000))
        });
        assert_eq!(ro, Err(2));
        let (fast, _) = crate::ui::capture(|| {
            check_map_access(&ctx, (0, 0x42), 0, 1, false, false, (1, 100_000))
        });
        assert_eq!(fast, Err(2));
        ctx.serial = Some("OTHER".into());
        assert!(check_map_access(&ctx, (0, 0x42), 0x10, 1, true, false, (0, 100_000)).is_ok());
    }

    #[test]
    fn partial_map_load_names_the_recovery_steps() {
        let (code, captured) = crate::ui::capture(|| partial_map_load(2, 1));
        assert_eq!(code, 1);
        assert!(captured.hints[0].contains("info --iic 2"));
        assert!(captured.hints[0].contains("reset --ch 2"));
    }

    #[test]
    fn the_logged_command_line_leaves_out_the_logging_options() {
        let line = command_line(
            [
                "read",
                "0x20",
                "--log-file",
                "C:\\my logs\\a.log",
                "--addr",
                "0x45",
                "--log-file=x",
                "--log",
                "--no-log",
            ]
            .map(String::from),
        );
        assert_eq!(line, "read 0x20 --addr 0x45");
        // An argument with spaces is quoted, so the line can be read back.
        assert_eq!(
            command_line(["slave", "write", "aa bb"].map(String::from)),
            r#"slave write "aa bb""#
        );
    }

    #[test]
    fn completion_scripts_do_not_offer_the_hidden_command() {
        use clap_complete::Shell::{Bash, Elvish, Fish, PowerShell, Zsh};
        let cases = [
            (Bash, " i2c ", "__subcmd__i2c"),
            (Zsh, "'i2c:", "(i2c)"),
            (Fish, "-a \"i2c\"", "using_subcommand i2c"),
            (PowerShell, "new('i2c',", "'si104;i2c'"),
            (Elvish, "cand i2c ", "&'si104;i2c'"),
        ];
        for (shell, candidate, branch) in cases {
            let script = completion_script(shell);
            assert!(!script.contains(candidate), "{shell:?} offers i2c");
            assert!(script.contains(branch), "{shell:?} lost the i2c branch");
        }
    }

    #[test]
    fn replaced_cli_options_are_rejected() {
        assert!(Cli::try_parse_from(["si104", "slave", "configure"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "slave", "configure", "0x42"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "slave", "write", "cafe"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "raw", "0", "0x1f"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "reset"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "abort"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "reset", "--ch", "2"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "slave", "invalid"]).is_err());
        assert!(Cli::try_parse_from(["si104", "recover", "reset"]).is_err());
        assert!(Cli::try_parse_from(["si104", "recover", "abort"]).is_err());
        assert!(Cli::try_parse_from(["si104", "slave", "--action", "configure"]).is_err());
        assert!(Cli::try_parse_from(["si104", "scan", "--ch", "2"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "info", "--iic", "2"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "info", "--ch", "2"]).is_err());
        assert!(Cli::try_parse_from(["si104", "map", "examples/slave-register.toml"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "slave", "load", "x.toml"]).is_err());
        assert!(Cli::try_parse_from(["si104", "map"]).is_err());
        assert!(Cli::try_parse_from(["si104", "map", "x.toml", "--ch", "2"]).is_err());
        assert!(Cli::try_parse_from(["si104", "scan", "--channel", "2"]).is_err());
        assert!(Cli::try_parse_from(["si104", "scan", "--mode", "1"]).is_err());
        assert!(Cli::try_parse_from(["si104", "scan", "--bus-hz", "250000"]).is_err());
        assert!(Cli::try_parse_from(["si104", "slave", "write", "--data", "cafe"]).is_err());
        assert!(Cli::try_parse_from(["si104", "slave", "read", "--size", "2"]).is_err());
        assert!(Cli::try_parse_from(["si104", "slave", "configure", "--addr", "0x42"]).is_err());
        assert!(
            Cli::try_parse_from(["si104", "raw", "--interface", "0", "--command", "0x1f"]).is_err()
        );
        assert!(Cli::try_parse_from(["si104", "slave", "configure", "--logic", "raw"]).is_ok());
        assert!(
            Cli::try_parse_from(["si104", "slave", "configure", "--slave-mode", "raw"]).is_err()
        );
    }

    #[test]
    fn an_i2c_timeout_stops_at_what_the_sdk_takes() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once("si104").chain(args.iter().copied())).is_ok()
        };
        assert!(parse(&[
            "read",
            "0x20",
            "--addr",
            "0x45",
            "--timeout",
            "60000"
        ]));
        for command in [
            vec!["read", "0x20", "--addr", "0x45", "--timeout", "60001"],
            vec!["i2c", "--addr", "0x45", "--rx", "1", "--timeout", "65535"],
            vec![
                "write",
                "0x20",
                "aa",
                "--addr",
                "0x45",
                "--timeout",
                "60001",
            ],
            vec!["slave", "configure", "0x42", "--timeout", "60001"],
        ] {
            assert!(!parse(&command), "{command:?}");
        }
    }

    #[test]
    fn the_usb_deadline_leaves_a_timeout_room_to_expire_first() {
        assert_eq!(usb_timeout_ms(0), 3000, "0 is the firmware's default");
        assert_eq!(usb_timeout_ms(1000), 3000);
        assert_eq!(usb_timeout_ms(2000), 3500);
        assert_eq!(usb_timeout_ms(60_000), 61_500);
    }

    #[test]
    fn slave_mode_takes_the_names_and_still_the_numbers() {
        let mode = |value: &str| match Cli::try_parse_from([
            "si104",
            "slave",
            "configure",
            "--logic",
            value,
        ])
        .unwrap()
        .command
        {
            Some(Commands::Slave { slave_mode, .. }) => slave_mode,
            _ => panic!("not a slave command"),
        };
        assert_eq!(mode("raw"), Some(0));
        assert_eq!(mode("mailbox"), Some(1));
        assert_eq!(mode("register"), Some(2));
        assert_eq!(mode("2"), Some(2));
        assert!(Cli::try_parse_from(["si104", "slave", "configure", "--logic", "3"]).is_err());
        // The names are what the help and Tab completion list.
        let root = Cli::command();
        let slave = root.find_subcommand("slave").unwrap();
        let names: Vec<String> = slave
            .get_arguments()
            .find(|arg| arg.get_long() == Some("logic"))
            .unwrap()
            .get_value_parser()
            .possible_values()
            .unwrap()
            .map(|value| value.get_name().to_string())
            .collect();
        assert_eq!(names, ["raw", "mailbox", "register"].map(String::from));
    }

    #[test]
    fn the_hints_name_the_fix_claps_tip_gets_wrong() {
        let error = |args: &[&str]| match Cli::try_parse_from(
            std::iter::once("si104").chain(args.iter().copied()),
        ) {
            Err(error) => error,
            Ok(_) => panic!("the arguments must be rejected: {args:?}"),
        };
        let hint = |command: &str, args: &[&str], shell: bool| {
            argument_hint(Some(command), &error(args), shell)
        };
        assert_eq!(
            hint(
                "slave",
                &["slave", "configure", "--reg", "0x10"],
                true
            )
            .as_deref(),
            Some("the slave command takes no register: put REG after `read` or `write`; a register-mode slave is `--logic register`")
        );
        assert_eq!(
            hint("foobar", &["foobar"], true).as_deref(),
            Some("type `help` to list the commands")
        );
        // Nothing is added where clap's message is right.
        assert_eq!(hint("i2c", &["i2c", "--reg", "0x20"], true), None);
        assert_eq!(hint("foobar", &["foobar"], false), None);
        assert_eq!(
            hint("scan", &["scan", "--chanel", "0"], true),
            None,
            "a typo: clap's own tip is right"
        );
    }

    #[test]
    fn profile_is_read_before_or_after_the_command() {
        let profile = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once("si104").chain(args.iter().copied()))
                .expect("--profile parses")
                .profile
        };
        assert_eq!(
            profile(&["--profile", "lab", "scan"]).as_deref(),
            Some("lab")
        );
        // Where people type it first: after the command.
        assert_eq!(
            profile(&["scan", "--profile", "lab"]).as_deref(),
            Some("lab")
        );
        assert_eq!(
            profile(&["config", "--profile=lab"]).as_deref(),
            Some("lab")
        );
        assert_eq!(profile(&["scan"]).as_deref(), None);
    }

    #[test]
    fn a_piped_shell_logs_like_a_one_shot_command() {
        use super::journal::Scope;
        assert!(matches!(log_scope(true, true), Scope::Day));
        assert!(matches!(log_scope(false, false), Scope::Day));
        assert!(matches!(log_scope(false, true), Scope::Session));
    }

    #[test]
    fn json_is_a_global_flag_read_before_or_after_the_command() {
        let json = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once("si104").chain(args.iter().copied()))
                .unwrap()
                .json
        };
        assert!(json(&["--json", "scan"]));
        assert!(json(&["read", "0x20", "--json"]));
        assert!(!json(&["scan"]));
    }

    #[test]
    fn no_log_cannot_be_combined_with_logging_options() {
        assert!(Cli::try_parse_from(["si104", "--no-log", "--log", "config"]).is_err());
        assert!(
            Cli::try_parse_from(["si104", "--no-log", "--log-file", "session.log", "config"])
                .is_err()
        );
        assert!(Cli::try_parse_from(["si104", "--no-log", "config"]).is_ok());
    }

    #[test]
    fn vcc_persist_requires_an_explicit_output_state() {
        let cli = Cli::try_parse_from(["si104", "vcc", "--persist"]).unwrap();
        assert_eq!(run(cli.command.unwrap(), &Ctx::default()), Err(2));
        assert!(Cli::try_parse_from(["si104", "vcc", "--on", "--persist"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "vcc", "--off", "--persist"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "vcc"]).is_ok());
    }

    #[test]
    fn register_commands_accept_ten_bit_addresses_only_when_requested() {
        assert!(
            Cli::try_parse_from(["si104", "read", "0x20", "--addr", "0x155", "--addr10",]).is_ok()
        );
        assert!(Cli::try_parse_from([
            "si104", "write", "0x20", "aa", "--addr", "0x155", "--addr10",
        ])
        .is_ok());
        assert!(check_i2c_args(0, 0x3ff, 100_000, 0, true).is_ok());
        assert!(check_i2c_args(0, 0x400, 100_000, 0, true).is_err());
        assert!(check_i2c_args(0, 0x155, 100_000, 0, false).is_err());
        assert_eq!(master_cfg(0x155, 100_000, 0, 1000, true).addr_10bit, 1);
    }

    #[test]
    fn config_alone_is_the_same_as_config_show() {
        assert!(Cli::try_parse_from(["si104", "--profile", "lab", "config", "show"]).is_ok());
        assert!(Cli::try_parse_from(["si104", "config"]).is_ok());
    }

    #[test]
    fn the_subcommands_are_the_short_names() {
        let root = Cli::command();
        let names: Vec<String> = root
            .get_subcommands()
            .map(|command| command.get_name().to_string())
            .filter(|name| name != "help")
            .collect();
        assert_eq!(
            names,
            [
                "comp", "config", "list", "info", "vcc", "i2c", "scan", "read", "write", "map",
                "slave", "reset", "abort", "spi", "spitx", "spist", "spistop", "raw", "watch",
            ]
            .map(String::from)
        );
        // The long names are gone, not hidden behind aliases.
        for old in [
            "recover",
            "enumerate",
            "read-regs",
            "write-regs",
            "i2c-control",
            "vcc-control",
            "spi-tx-words",
            "spi-status",
            "spi-abort",
            "completions",
        ] {
            assert!(
                Cli::try_parse_from(["si104", old, "--help"]).is_err(),
                "{old}"
            );
        }
    }

    #[test]
    fn config_show_rows_report_resolved_values_and_mask_the_serial() {
        let ctx = Ctx {
            serial: Some("SI104ABCDEF".to_string()),
            serial_override: None,
            profile: Some("lab".to_string()),
            channel: 2,
            mode: 3,
            bus_hz: 250_000,
            addr: None,
            role: None,
            json: false,
            active_regmap: None,
            pending_regmap: None,
        };
        assert_eq!(
            config_rows(&ctx, Some(Path::new("C:/cfg/si104.toml"))),
            vec![
                ("Config file", "C:/cfg/si104.toml".to_string()),
                ("Profile", "lab".to_string()),
                ("Adapter", "...CDEF".to_string()),
                ("I2C", "channel=2 rate=250 kHz (custom)".to_string()),
            ]
        );
    }

    #[test]
    fn config_show_uses_defaults_when_no_file_or_adapter_is_selected() {
        let rows = config_rows(&Ctx::default(), None);
        assert_eq!(rows[0].1, "(not found; using built-in defaults)");
        assert_eq!(rows[2].1, "auto (first adapter)");
    }
}
