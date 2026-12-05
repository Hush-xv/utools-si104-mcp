//! Shared helpers: hex parsing/formatting, binary decoders and error
//! reporting with the semantics ported from the MCP server
//! (mcp_server/server.py).
//!
//! Decoders return the rows of a `Label: value` block; a reply too short to
//! decode is an error.

use crate::ui;
use si104::Error;
use std::time::Duration;

/// SDK Guide section 8 error table (official meanings of the unified codes).
fn code_meaning(code: i32) -> &'static str {
    match code {
        -1 => "invalid parameter",
        -2 => "device not found",
        -3 => "interface or device busy",
        -4 => "timeout",
        -5 => "USB disconnect",
        -6 => "malformed reply",
        -7 => "unsupported",
        -8 => "USB or other IO error",
        -9 => "buffer too small",
        -10 => "device rejected the request",
        -11 => "multiple devices - specify --serial",
        _ => "unknown code",
    }
}

/// Firmware status names from the Technical Manual, section 5.
fn firmware_status_meaning(status: u16) -> &'static str {
    match status {
        1 => "BAD_MAGIC",
        2 => "BAD_VERSION",
        3 => "BAD_LENGTH",
        4 => "BAD_CMD",
        5 => "BAD_STATE",
        6 => "BAD_PARAM",
        7 => "IO_ERROR",
        8 => "TIMEOUT",
        9 => "UNSUPPORTED",
        10 => "BUSY",
        11 => "NO_POWER",
        _ => "unknown status",
    }
}

/// Parse hex bytes: "aabb", "0xAABB", bytes separated by spaces. Each
/// space-separated group may carry one `0x` prefix, as people write after
/// `--addr 0x45`: `0xca 0xfe`. A doubled one is a typo (parity with
/// server.py).
pub fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let mut cleaned = String::new();
    for group in s.split_whitespace() {
        let digits = group
            .get(..2)
            .filter(|prefix| prefix.eq_ignore_ascii_case("0x"))
            .map_or(group, |_| &group[2..]);
        cleaned.push_str(digits);
    }
    if cleaned.is_empty() {
        return Ok(Vec::new());
    }
    if !cleaned.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("bad hex in {s:?}"));
    }
    if !cleaned.len().is_multiple_of(2) {
        return Err(format!("hex must have even length: {s:?}"));
    }
    (0..cleaned.len() / 2)
        .map(|i| {
            u8::from_str_radix(&cleaned[i * 2..i * 2 + 2], 16)
                .map_err(|_| format!("bad hex in {s:?}"))
        })
        .collect()
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Parse an integer: decimal, or hex with a 0x/0X prefix (addresses,
/// registers, commands). Digits only.
pub fn parse_int(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let (digits, radix) = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(digits) => (digits, 16),
        None => (t, 10),
    };
    // from_str_radix would also accept a leading '+'.
    if digits.is_empty() || digits.starts_with('+') {
        return Err(format!("bad number: {s:?}"));
    }
    u64::from_str_radix(digits, radix).map_err(|_| format!("bad number: {s:?}"))
}

/// A count as people type it after an address in hex: `4` or `0x04`. Fits
/// in a u32.
pub fn parse_count(s: &str) -> Result<u32, String> {
    u32::try_from(parse_int(s)?).map_err(|_| format!("number is too large: {s:?}"))
}

/// Parse a rate in Hz with an optional `k` / `m` suffix: "250000", "100k",
/// "1M". Digits only.
pub fn parse_hz(value: &str) -> Result<u32, String> {
    let value = value.trim().to_ascii_lowercase();
    let (number, multiplier) = if let Some(number) = value.strip_suffix('k') {
        (number, 1_000u32)
    } else if let Some(number) = value.strip_suffix('m') {
        (number, 1_000_000u32)
    } else {
        (value.as_str(), 1)
    };
    // parse() would also accept a leading '+'.
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("bad rate: {value:?}"));
    }
    number
        .parse::<u32>()
        .ok()
        .and_then(|hz| hz.checked_mul(multiplier))
        .ok_or_else(|| format!("rate is too large: {value:?}"))
}

const RATE_HELP: &str = "rate must be 10k..1m, e.g. 100k, 400k or 250k";

/// An I2C bus rate: the firmware presets 100k / 400k / 1M (TM section 8), or
/// any other rate from 10 kHz to 1 MHz in custom mode. Plain digits are Hz.
pub fn parse_rate(value: &str) -> Result<(u8, u32), String> {
    let hz = parse_hz(value).map_err(|_| RATE_HELP.to_string())?;
    if !(10_000..=1_000_000).contains(&hz) {
        return Err(RATE_HELP.to_string());
    }
    let mode = match hz {
        100_000 => 0,
        400_000 => 1,
        1_000_000 => 2,
        _ => 3,
    };
    Ok((mode, hz))
}

const DURATION_HELP: &str = "a duration needs a unit: `200ms`, `1s` or `1.5s`";

// shortcut: a day at most; raise it if a script ever waits longer.
const MAX_DURATION_MS: u64 = 86_400_000;

/// A wait as people write it: `200ms`, `1s`, `1.5s`. A bare number is
/// ambiguous (ms? s?), so it needs the unit.
pub fn parse_duration(value: &str) -> Result<Duration, String> {
    let value = value.trim();
    let (number, unit_ms) = match (value.strip_suffix("ms"), value.strip_suffix('s')) {
        (Some(number), _) => (number, 1),
        (None, Some(number)) => (number, 1000),
        _ => return Err(DURATION_HELP.to_string()),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || (number.contains('.') && !digits(fraction)) {
        return Err(DURATION_HELP.to_string());
    }
    // Milliseconds at most: a fourth digit of the fraction is cut off.
    let fraction = format!("{fraction:0<3}");
    let fraction_ms = fraction[..3].parse::<u64>().expect("digits") * unit_ms / 1000;
    whole
        .parse::<u64>()
        .ok()
        .and_then(|whole| whole.checked_mul(unit_ms))
        .and_then(|whole| whole.checked_add(fraction_ms))
        .filter(|ms| *ms <= MAX_DURATION_MS)
        .map(Duration::from_millis)
        .ok_or_else(|| format!("a duration is at most {MAX_DURATION_MS}ms (a day)"))
}

const TIMEOUT_HELP: &str =
    "a timeout is a number of milliseconds, or says so: `500ms`, `2s` or `1.5s`";

/// A timeout as people write it: a bare number is milliseconds; `500ms`
/// and `2s` say so, as `--interval` and `sleep` do.
pub fn parse_timeout_ms(value: &str) -> Result<u32, String> {
    let text = value.trim();
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().map_err(|_| "timeout is too large".to_string());
    }
    // A day at most, so the milliseconds fit.
    Ok(parse_duration(text)
        .map_err(|_| TIMEOUT_HELP.to_string())?
        .as_millis() as u32)
}

/// `--timeout` of the I2C commands: 0..60000 ms, 0 being the firmware's
/// default, which is all the SDK takes.
pub fn parse_i2c_timeout(value: &str) -> Result<u16, String> {
    let ms = parse_timeout_ms(value)?;
    u16::try_from(ms)
        .ok()
        .filter(|ms| *ms <= 60_000)
        .ok_or_else(|| format!("timeout must be 0..60000 ms, got {value:?}"))
}

/// One line of help when the USB library itself is missing.
const LIBUSB_HELP: &str = "libusb could not be loaded: set SI104_LIBUSB to the libusb-1.0 library (on macOS the libusb-1.0.dylib shipped with the SDK; on Windows libusb-1.0.dll goes next to si104.exe; on Linux install the libusb-1.0 package)";

/// What to add when the SDK could not load libusb; `None` for any other
/// error.
pub fn missing_library_help(e: &Error) -> Option<&'static str> {
    e.message
        .contains("cannot load libusb")
        .then_some(LIBUSB_HELP)
}

/// Print a device error with the verified semantics from the MCP server:
/// NO_POWER hint (fw=11), bus timeout hint (fw=8), completion_unknown
/// warning, and the official meaning of the unified code.
pub fn report_device_error(e: &Error, context: &str) {
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] util::report_device_error: context={context} code={} backend_code={} firmware_status={} completion_unknown={}",
        e.code, e.backend_code, e.firmware_status, e.completion_unknown
    );
    let codes = [
        ("code", format!("{} ({})", e.code, code_meaning(e.code))),
        ("backend", e.backend_code.to_string()),
        (
            "firmware_status",
            if e.firmware_status == 0 {
                "0".to_string()
            } else {
                format!(
                    "{} ({})",
                    e.firmware_status,
                    firmware_status_meaning(e.firmware_status)
                )
            },
        ),
        ("completion_unknown", e.completion_unknown.to_string()),
    ];
    ui::error_report(&format!("[{context}] {}", e.message), &codes);
    ui::device_error_codes(
        e.code,
        e.backend_code,
        e.firmware_status,
        e.completion_unknown,
    );
    crate::journal::result(&ui::kv(&codes));
    match e.firmware_status {
        11 => ui::hint("NO_POWER - enable the shared VCC output first: si104 vcc --on"),
        8 => ui::hint(
            "bus timeout - check wiring; a slave channel holding the bus is cleared by \
             `reset --ch N`",
        ),
        7 => ui::hint("the target did not ACK or the bus errored - check the address and wiring"),
        _ => {}
    }
    if let Some(help) = missing_library_help(e) {
        #[cfg(debug_assertions)]
        eprintln!("[debug] util::report_device_error: result=libusb-missing-hinted");
        ui::hint(help);
    }
    if e.completion_unknown {
        ui::note(
            "completion_unknown=true - the transfer may have hit the bus; verify device state before re-sending",
        );
    }
}

/// One line of help for an adapter another program has open.
const BUSY_HELP: &str = "Another program may be using it, such as the uTools app, the MCP server or another si104; close that program and retry";

/// What to print for a failed `Device::open`: a short message and one line of
/// help, the way espflash reports a missing serial port. The help names the
/// command or setting to use next; the cause is not guessed. `None` when no
/// next step is known, so the caller keeps the full report.
fn open_error_text(e: &Error, serial: Option<&str>) -> Option<(String, Option<String>)> {
    Some(match e.code {
        -2 => match serial {
            Some(serial) => (
                format!("The adapter '{serial}' could not be found"),
                Some(
                    "Make sure the correct adapter is connected; `si104 list` lists the connected adapters"
                        .to_string(),
                ),
            ),
            None => (
                "No SI104 adapter could be detected".to_string(),
                Some("Make sure the adapter is connected to the host system".to_string()),
            ),
        },
        -11 => (
            "No adapter was selected".to_string(),
            Some(
                "Provide the adapter via --serial, the SI104_SERIAL environment variable or the si104.toml configuration file"
                    .to_string(),
            ),
        ),
        -3 => ("The adapter is busy".to_string(), Some(BUSY_HELP.to_string())),
        // LIBUSB_ERROR_ACCESS is not the unified "busy" code. On Windows it
        // is what the SDK reports (code -8) while another program holds the
        // adapter; measured with a second process holding it. Elsewhere the
        // cause is not known, so the full report stays.
        _ if e.backend_code == -3 && cfg!(target_os = "windows") => (
            "The adapter could not be opened: USB access denied".to_string(),
            Some(BUSY_HELP.to_string()),
        ),
        _ => return None,
    })
}

/// Opening the adapter failed.
pub fn report_open_error(e: &Error, serial: Option<&str>) {
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] util::report_open_error: serial={} code={} backend_code={}",
        serial.unwrap_or("auto"),
        e.code,
        e.backend_code
    );
    match open_error_text(e, serial) {
        Some((message, help)) => {
            ui::error(&message);
            if let Some(help) = help {
                ui::hint(&help);
            }
        }
        // No known next step: keep the code, backend and status on screen.
        None => report_device_error(e, "open"),
    }
    // Both mean the adapter itself was not reached.
    if (e.code == -2 && serial.is_none()) || e.backend_code == -3 {
        print_setup_hints();
    }
    ui::device_error_codes(
        e.code,
        e.backend_code,
        e.firmware_status,
        e.completion_unknown,
    );
}

/// Shown when no adapter could be detected, as probe-rs does: only on Linux,
/// where access needs a udev rule, and without guessing the exact cause.
/// `SI104_DISABLE_SETUP_HINTS` turns them off.
fn print_setup_hints() {
    #[cfg(target_os = "linux")]
    linux_setup_hints();
}

#[cfg(target_os = "linux")]
fn linux_setup_hints() {
    if std::env::var_os("SI104_DISABLE_SETUP_HINTS").is_some() {
        return;
    }
    eprintln!(
        "If the adapter is plugged in but not detected, it is most likely a permissions problem."
    );
    eprintln!(
        "Your user needs read and write access to its USB device: install the SDK's udev rule, 99-si104.rules."
    );
    eprintln!("See https://www.lanmotion.com/docs/utools-si104/ for how to set up access.");
}

/// Scan allowlist (hardware-verified): only a NACK confirms that nobody sits
/// at the probed address. A timeout can also mean a stuck bus, so it must
/// abort the scan instead of being counted as an empty address.
pub fn is_scan_absent(e: &Error) -> bool {
    e.code == -10 && e.firmware_status == 7
}

/// `0x42 (0x84 W) (0x85 R)`: an address as `scan` lists it, 7-bit and in
/// the 8-bit read and write forms a datasheet or a logic analyzer shows.
pub fn address_forms(address: u8) -> String {
    format!(
        "0x{address:02X} (0x{:02X} W) (0x{:02X} R)",
        address << 1,
        address << 1 | 1
    )
}

/// The way out of an address a master command refuses: `None` when it is
/// a 10-bit one used as such. The 8-bit form of a datasheet is the common
/// slip, so where the value could be one (0x10..=0xEF covers 7-bit
/// 0x08..=0x77) the 7-bit address is named, and the 10-bit way out with it.
pub fn address_hint(address: u64, addr10: bool) -> Option<String> {
    if addr10 || address > 1023 {
        return None;
    }
    let ten_bit = "this is a 10-bit address; add --addr10";
    if (0x10..=0xEF).contains(&address) {
        let seven = address >> 1;
        return Some(format!(
            "--addr takes the 7-bit address: if {address:#04x} is the 8-bit form a datasheet lists, use {seven:#04x} ({:#04x} W, {:#04x} R); otherwise {ten_bit}",
            seven << 1,
            seven << 1 | 1
        ));
    }
    Some(ten_bit.to_string())
}

/// The way out of an address typed as a bare decimal: `42` is 0x2A, where
/// datasheets give I2C addresses in hex. `None` for one typed in hex, and
/// below 10, where the two readings are the same digits.
pub fn decimal_address_hint(typed: &str, address: u64) -> Option<String> {
    let typed = typed.trim();
    let in_hex = typed.starts_with("0x") || typed.starts_with("0X");
    if in_hex || !(10..=0x3FF).contains(&address) {
        return None;
    }
    Some(format!(
        "the address was read as decimal {address}, which is 0x{address:02X}; datasheets give I2C addresses in hex, so 0x{typed} may be what you meant"
    ))
}

/// An I/O error in English. The OS gives its message in the system
/// language, and the rest of the output is English.
pub fn io_reason(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match (error.kind(), error.raw_os_error()) {
        (ErrorKind::NotFound, Some(code)) => format!("no such file or folder (os error {code})"),
        (ErrorKind::PermissionDenied, Some(code)) => {
            format!("access denied (os error {code})")
        }
        (ErrorKind::AlreadyExists, Some(code)) => format!("file already exists (os error {code})"),
        (ErrorKind::NotADirectory, Some(code)) => {
            format!("a folder in the path is a file (os error {code})")
        }
        // The kind names the class of failure, the number the case.
        (_, Some(code)) => format!("{:?} (os error {code})", error.kind()),
        // Not from the OS: already the words of whoever reported it.
        (_, None) => error.to_string(),
    }
}

/// Whether a channel's status says it is an initialized slave.
pub fn channel_is_slave(raw: &[u8]) -> bool {
    raw.len() >= 32 && raw[0] == 1 && raw[3] != 0
}

/// `master`, or `slave 0x42` for an initialized slave: what the master
/// commands care about, since they take any other channel as a master.
pub fn channel_summary(raw: &[u8]) -> Result<String, String> {
    if raw.len() < 32 {
        return Err(short_reply("status", raw));
    }
    if channel_is_slave(raw) {
        Ok(format!(
            "slave 0x{:02X}",
            u16::from_le_bytes([raw[8], raw[9]])
        ))
    } else {
        Ok("master".to_string())
    }
}

/// `on, 3096 mV`: the shared VCC rail (VCC_THRESHOLD reply) on one line.
pub fn vcc_summary(raw: &[u8]) -> Result<String, String> {
    if raw.len() < 10 {
        return Err(short_reply("VCC", raw));
    }
    Ok(format!(
        "{}, {} mV",
        if raw[0] != 0 { "on" } else { "off" },
        u16::from_le_bytes([raw[8], raw[9]])
    ))
}

/// One `Label: value` line of a block.
pub type Row = (&'static str, String);

fn short_reply(what: &str, raw: &[u8]) -> String {
    format!(
        "{what}: short reply ({} bytes), raw_hex={}",
        raw.len(),
        to_hex(raw)
    )
}

fn yes_no(value: bool) -> String {
    if value { "yes" } else { "no" }.to_string()
}

/// 50000 -> "50 kHz", 40000000 -> "40 MHz", 25500 -> "25500 Hz".
fn hz(value: u32) -> String {
    if value != 0 && value.is_multiple_of(1_000_000) {
        format!("{} MHz", value / 1_000_000)
    } else if value != 0 && value.is_multiple_of(1_000) {
        format!("{} kHz", value / 1_000)
    } else {
        format!("{value} Hz")
    }
}

/// Bus rate of a channel from its speed mode (TM section 8: 0 standard,
/// 1 fast, 2 fast-plus, 3 custom).
pub fn speed(mode: u8, bus_hz: u32) -> String {
    match mode {
        0 => "100 kHz".to_string(),
        1 => "400 kHz".to_string(),
        2 => "1 MHz".to_string(),
        3 => format!("{} (custom)", hz(bus_hz)),
        other => format!("mode {other}, {}", hz(bus_hz)),
    }
}

/// Decode capabilities: "<BBBBIIII" = 20 bytes (parity with server.py).
pub fn caps_rows(raw: &[u8]) -> Result<Vec<Row>, String> {
    if raw.len() < 20 {
        return Err(short_reply("capabilities", raw));
    }
    let u32_at = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().unwrap());
    Ok(vec![
        ("Protocol", format!("{}.{}", raw[0], raw[1])),
        ("Kind", raw[2].to_string()),
        ("Channels", raw[3].to_string()),
        ("Features", format!("0x{:X}", u32_at(4))),
        ("Roles", format!("0x{:X}", u32_at(8))),
        ("I/O modes", format!("0x{:X}", u32_at(12))),
        ("Data bits", format!("0x{:X}", u32_at(16))),
    ])
}

/// Decode limits: "<8HIIHH" = 28 bytes (parity with server.py).
pub fn limits_rows(raw: &[u8]) -> Result<Vec<Row>, String> {
    if raw.len() < 28 {
        return Err(short_reply("limits", raw));
    }
    let h = |i: usize| u16::from_le_bytes(raw[i..i + 2].try_into().unwrap());
    let u = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().unwrap());
    Ok(vec![
        ("Payload", format!("{} bytes", h(0))),
        ("TX", format!("{} bytes", h(2))),
        ("RX", format!("{} bytes", h(4))),
        ("Register write", format!("{} bytes", h(6))),
        ("Mailbox", format!("{} bytes", h(8))),
        ("Long TX", format!("{} bytes, {} words", h(10), h(12))),
        ("Chunk", format!("{} bytes", h(14))),
        ("Clock", format!("{}..{}", hz(u(16)), hz(u(20)))),
        ("Timeout", format!("{}..{} ms", h(24), h(26))),
    ])
}

/// Decode the 32-byte I2C channel status (TM section 8). Returns the rows
/// and the error count, which the caller may want to comment on.
pub fn status_rows(raw: &[u8]) -> Result<(Vec<Row>, u32), String> {
    if raw.len() < 32 {
        return Err(short_reply("status", raw));
    }
    let u8_at = |i: usize| raw[i];
    let u16_at = |i: usize| u16::from_le_bytes(raw[i..i + 2].try_into().unwrap());
    let u32_at = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().unwrap());
    let logic_mode = match u8_at(20) {
        0 => "raw",
        1 => "mailbox",
        2 => "register",
        _ => "unknown",
    };
    Ok((
        vec![
            (
                "Role",
                if u8_at(0) == 1 { "slave" } else { "master" }.to_string(),
            ),
            ("Initialized", yes_no(u8_at(3) != 0)),
            (
                "Address width",
                if u8_at(2) != 0 { "10-bit" } else { "7-bit" }.to_string(),
            ),
            ("Speed", speed(u8_at(1), u32_at(4))),
            ("Address", format!("0x{:02X}", u16_at(8))),
            ("Timeout", format!("{} ms", u16_at(10))),
            (
                "Transactions",
                format!("{} ({} errors)", u32_at(12), u32_at(16)),
            ),
            ("Logic mode", logic_mode.to_string()),
            ("Register width", format!("{} bits", u8_at(21))),
            ("Register pointer", format!("0x{:02X}", u16_at(22))),
            ("Mailbox RX", format!("{} bytes", u16_at(24))),
            ("Mailbox TX", format!("{} bytes", u16_at(26))),
            (
                "Events",
                format!("{} pending, {} dropped", u16_at(28), u16_at(30)),
            ),
        ],
        u32_at(16),
    ))
}

/// Decode VCC_THRESHOLD (0x1F) reply: BBHHBBH = 10 bytes (TM section 8).
pub fn vcc_rows(raw: &[u8]) -> Result<Vec<Row>, String> {
    if raw.len() < 10 {
        return Err(short_reply("VCC", raw));
    }
    let u16_at = |i: usize| u16::from_le_bytes(raw[i..i + 2].try_into().unwrap());
    Ok(vec![
        ("Output", yes_no(raw[0] != 0)),
        ("Persisted", yes_no(raw[1] != 0)),
        ("Threshold", format!("{} mV", u16_at(2))),
        ("Measured", format!("{} mV", u16_at(8))),
        ("ADC", format!("{} mV", u16_at(4))),
        ("Fail reason", raw[6].to_string()),
        ("Op result", raw[7].to_string()),
    ])
}

/// Decode SPI_TX_STATUS: BB5HI = 16 bytes (TM section 7.2).
pub fn tx_status_rows(raw: &[u8]) -> Result<Vec<Row>, String> {
    if raw.len() < 16 {
        return Err(short_reply("SPI TX status", raw));
    }
    let state = match raw[0] {
        0 => "idle",
        1 => "uploading",
        2 => "committable",
        3 => "done_ok",
        4 => "done_error",
        5 => "cancelled_or_expired",
        _ => "unknown",
    };
    let u16_at = |i: usize| u16::from_le_bytes(raw[i..i + 2].try_into().unwrap());
    let u32_at = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().unwrap());
    // The result is a firmware status: BAD_STATE before a commit, TIMEOUT
    // after one (TM section 7.2).
    let result = match u16_at(10) {
        status @ 1..=11 => format!("{status} ({})", firmware_status_meaning(status)),
        status => status.to_string(),
    };
    Ok(vec![
        ("State", state.to_string()),
        ("Total bytes", u16_at(2).to_string()),
        ("Received bytes", u16_at(4).to_string()),
        ("Begin sequence", u16_at(6).to_string()),
        ("Commit sequence", u16_at(8).to_string()),
        ("Result", result),
        ("Session", u32_at(12).to_string()),
    ])
}

/// Print a decoded reply as a block; a reply too short to decode is an
/// error. Returns whether it decoded.
pub fn show(title: Option<&str>, rows: Result<Vec<Row>, String>) -> bool {
    match rows {
        Ok(rows) => {
            ui::block(title, &rows);
            true
        }
        Err(message) => {
            ui::error(&message);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_rejects_non_ascii_without_panicking() {
        assert!(parse_hex("aéa").is_err());
        assert_eq!(parse_hex("aa bb").unwrap(), [0xaa, 0xbb]);
        // One optional prefix; a doubled one is a typo.
        assert_eq!(parse_hex("0Xab").unwrap(), [0xab]);
        assert!(parse_hex("0x0x12").is_err());
        assert!(parse_hex("0X0Xab").is_err());
        assert_eq!(parse_hex("0x").unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn parse_int_takes_digits_and_one_hex_prefix() {
        assert_eq!(parse_int("42").unwrap(), 42);
        assert_eq!(parse_int(" 0x2A ").unwrap(), 42);
        for bad in ["+5", "0x+5", "-1", "", "0x", "18446744073709551616"] {
            assert!(parse_int(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn limits_and_tx_status_rows_decode_sample_replies() {
        let mut raw = [0u8; 28];
        raw[0..2].copy_from_slice(&512u16.to_le_bytes());
        raw[2..4].copy_from_slice(&504u16.to_le_bytes());
        raw[16..20].copy_from_slice(&50_000u32.to_le_bytes());
        raw[20..24].copy_from_slice(&40_000_000u32.to_le_bytes());
        raw[24..26].copy_from_slice(&1u16.to_le_bytes());
        raw[26..28].copy_from_slice(&60_000u16.to_le_bytes());
        let rows = limits_rows(&raw).unwrap();
        assert_eq!(rows[0], ("Payload", "512 bytes".to_string()));
        assert_eq!(rows[1], ("TX", "504 bytes".to_string()));
        assert_eq!(rows[7], ("Clock", "50 kHz..40 MHz".to_string()));
        assert_eq!(rows[8], ("Timeout", "1..60000 ms".to_string()));
        assert!(limits_rows(&raw[..27]).is_err());

        let mut raw = [0u8; 16];
        raw[0] = 3; // done_ok
        raw[2..4].copy_from_slice(&512u16.to_le_bytes());
        raw[10..12].copy_from_slice(&8u16.to_le_bytes());
        let rows = tx_status_rows(&raw).unwrap();
        assert_eq!(rows[0], ("State", "done_ok".to_string()));
        assert_eq!(rows[1], ("Total bytes", "512".to_string()));
        assert_eq!(rows[5], ("Result", "8 (TIMEOUT)".to_string()));
        raw[10..12].copy_from_slice(&99u16.to_le_bytes());
        assert_eq!(tx_status_rows(&raw).unwrap()[5].1, "99");
        raw[10..12].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(tx_status_rows(&raw).unwrap()[5].1, "0");
    }

    #[test]
    fn rates_read_as_people_write_them() {
        assert_eq!(hz(100_000), "100 kHz");
        assert_eq!(hz(40_000_000), "40 MHz");
        assert_eq!(hz(1_000_000), "1 MHz");
        assert_eq!(hz(25_500), "25500 Hz");
        assert_eq!(hz(0), "0 Hz");
    }

    #[test]
    fn rates_take_a_k_or_m_suffix_and_digits_only() {
        assert_eq!(parse_hz("250000").unwrap(), 250_000);
        assert_eq!(parse_hz("100k").unwrap(), 100_000);
        assert_eq!(parse_hz("40M").unwrap(), 40_000_000);
        for bad in ["", "k", "+1k", "1.5m", "4294967296k", "abc"] {
            assert!(parse_hz(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rates_map_to_presets_or_valid_custom_rates() {
        assert_eq!(parse_rate("100k").unwrap(), (0, 100_000));
        assert_eq!(parse_rate("400K").unwrap(), (1, 400_000));
        assert_eq!(parse_rate("1m").unwrap(), (2, 1_000_000));
        assert_eq!(parse_rate("250k").unwrap(), (3, 250_000));
        assert_eq!(parse_rate("123456").unwrap(), (3, 123_456));
        // Plain digits are Hz; a preset in Hz is still the preset.
        assert_eq!(parse_rate("100000").unwrap(), (0, 100_000));
        for invalid in ["9k", "2m", "1.5m", "", "+100k", "4294967296"] {
            assert_eq!(parse_rate(invalid).unwrap_err(), RATE_HELP, "{invalid:?}");
        }
    }

    #[test]
    fn open_errors_say_what_to_do_next() {
        let error = |code, backend| Error {
            code,
            backend_code: backend,
            firmware_status: 0,
            completion_unknown: false,
            message: "sdk message".to_string(),
        };
        let text = |code, backend| open_error_text(&error(code, backend), None);
        assert_eq!(text(-2, 0).unwrap().0, "No SI104 adapter could be detected");
        assert!(open_error_text(&error(-2, 0), Some("NOPE"))
            .unwrap()
            .0
            .contains("'NOPE'"));
        assert!(text(-11, 0).unwrap().1.unwrap().contains("--serial"));
        assert_eq!(text(-3, 0).unwrap().0, "The adapter is busy");
        // What the SDK reports on Windows while another program holds the adapter.
        if cfg!(target_os = "windows") {
            assert_eq!(
                text(-8, -3).unwrap().0,
                "The adapter could not be opened: USB access denied"
            );
        }
        // No known next step: the caller keeps the full report.
        assert!(text(-4, 0).is_none());
        assert!(text(-8, 7).is_none());
    }

    #[test]
    fn durations_need_a_unit_and_take_a_fraction() {
        assert_eq!(parse_duration("200ms").unwrap(), Duration::from_millis(200));
        assert_eq!(parse_duration("1s").unwrap(), Duration::from_secs(1));
        assert_eq!(parse_duration("1.5s").unwrap(), Duration::from_millis(1500));
        assert_eq!(
            parse_duration(" 0.25s ").unwrap(),
            Duration::from_millis(250)
        );
        // A fraction of a millisecond is cut off, not rounded up.
        assert_eq!(parse_duration("1.5ms").unwrap(), Duration::from_millis(1));
        assert_eq!(
            parse_duration("86400000ms").unwrap(),
            Duration::from_secs(86_400)
        );
        for bad in [
            "", "5", "1x", "-1s", "s", "1.5", ".5s", "1.s", "ms", "1.5.5s",
        ] {
            assert_eq!(parse_duration(bad).unwrap_err(), DURATION_HELP, "{bad:?}");
        }
        let day = "a duration is at most 86400000ms (a day)";
        assert_eq!(parse_duration("86400001ms").unwrap_err(), day);
        assert_eq!(parse_duration("99999999999999999999s").unwrap_err(), day);
    }

    #[test]
    fn an_address_is_listed_in_its_three_forms() {
        assert_eq!(address_forms(0x42), "0x42 (0x84 W) (0x85 R)");
        assert_eq!(address_forms(0x50), "0x50 (0xA0 W) (0xA1 R)");
        // The last 7-bit address scan probes; the shift must not overflow.
        assert_eq!(address_forms(0x77), "0x77 (0xEE W) (0xEF R)");
    }

    #[test]
    fn a_refused_address_is_shown_both_ways_out() {
        // The 8-bit forms of 7-bit 0x42: the write form and the read form.
        let hint = address_hint(0x84, false).unwrap();
        assert!(hint.contains("use 0x42 (0x84 W, 0x85 R)"), "{hint}");
        assert!(hint.ends_with("add --addr10"), "{hint}");
        assert!(address_hint(0x85, false).unwrap().contains("use 0x42"));
        // Outside the 8-bit range only the 10-bit reading is left.
        assert_eq!(
            address_hint(0x155, false).as_deref(),
            Some("this is a 10-bit address; add --addr10")
        );
        // A 10-bit address used as one is simply out of range.
        assert!(address_hint(0x400, true).is_none());
    }

    #[test]
    fn a_decimal_address_is_shown_in_hex() {
        let hint = decimal_address_hint("42", 42).unwrap();
        assert!(hint.contains("decimal 42, which is 0x2A"), "{hint}");
        assert!(hint.ends_with("so 0x42 may be what you meant"), "{hint}");
        // Typed in hex, or too small for the readings to differ.
        assert!(decimal_address_hint("0x42", 0x42).is_none());
        assert!(decimal_address_hint("9", 9).is_none());
        assert!(decimal_address_hint("0x155", 0x155).is_none());
    }

    #[test]
    fn hex_bytes_may_each_carry_a_prefix() {
        assert_eq!(
            parse_hex("0xca 0xfe 0xba 0xbe").unwrap(),
            [0xca, 0xfe, 0xba, 0xbe]
        );
        assert_eq!(parse_hex("0xca fe").unwrap(), [0xca, 0xfe]);
        assert_eq!(parse_hex("0x").unwrap(), Vec::<u8>::new());
        // One per group: a doubled one is still a typo.
        assert!(parse_hex("0x0xca").is_err());
        assert!(parse_hex("0xca0xfe").is_err());
    }

    #[test]
    fn counts_and_timeouts_take_what_people_type() {
        assert_eq!(parse_count("4").unwrap(), 4);
        assert_eq!(parse_count("0x04").unwrap(), 4);
        assert_eq!(parse_count("0x1F4").unwrap(), 500);
        assert!(parse_count("four").is_err());
        assert!(parse_count("0x100000000").is_err());

        assert_eq!(parse_timeout_ms("500").unwrap(), 500);
        assert_eq!(parse_timeout_ms("500ms").unwrap(), 500);
        assert_eq!(parse_timeout_ms("2s").unwrap(), 2000);
        assert_eq!(parse_timeout_ms("0.5s").unwrap(), 500);
        assert_eq!(parse_timeout_ms("2x").unwrap_err(), TIMEOUT_HELP);
        assert_eq!(parse_i2c_timeout("60000").unwrap(), 60_000);
        assert_eq!(parse_i2c_timeout("60s").unwrap(), 60_000);
        assert!(parse_i2c_timeout("61s").is_err());
        assert!(parse_i2c_timeout("60001").is_err());
    }

    #[test]
    fn a_missing_libusb_says_which_setting_finds_it() {
        let error = |message: &str| Error {
            code: -8,
            backend_code: 0,
            firmware_status: 0,
            completion_unknown: false,
            message: message.to_string(),
        };
        let missing = error("cannot load libusb: dlopen(libusb-1.0.so.0, 0x0006)");
        assert!(missing_library_help(&missing)
            .unwrap()
            .contains("SI104_LIBUSB"));
        assert!(missing_library_help(&error("device rejected command")).is_none());
    }

    #[test]
    fn io_errors_read_in_english() {
        // ERROR_PATH_NOT_FOUND on Windows, ENOENT elsewhere.
        let missing = std::io::Error::from_raw_os_error(if cfg!(windows) { 3 } else { 2 });
        let code = if cfg!(windows) { 3 } else { 2 };
        assert_eq!(
            io_reason(&missing),
            format!("no such file or folder (os error {code})")
        );
        // Not from the OS: already the words of whoever reported it.
        assert_eq!(io_reason(&std::io::Error::other("made up")), "made up");
        // ERROR_ALREADY_EXISTS on Windows, EEXIST elsewhere.
        let exists = std::io::Error::from_raw_os_error(if cfg!(windows) { 183 } else { 17 });
        assert!(
            io_reason(&exists).starts_with("file already exists"),
            "{}",
            io_reason(&exists)
        );
    }

    #[test]
    fn status_rows_name_what_the_firmware_reports() {
        let mut raw = [0u8; 32];
        raw[0] = 1; // role: slave
        raw[1] = 1; // mode: fast
        raw[3] = 1; // initialized
        raw[4..8].copy_from_slice(&400_000u32.to_le_bytes());
        raw[8..10].copy_from_slice(&0x45u16.to_le_bytes());
        raw[12..16].copy_from_slice(&12u32.to_le_bytes());
        raw[16..20].copy_from_slice(&3u32.to_le_bytes());
        raw[20] = 2; // register mode
        raw[21] = 16; // 16-bit register pointers
        let (rows, errors) = status_rows(&raw).unwrap();
        let row = |label: &str| {
            rows.iter()
                .find(|(l, _)| *l == label)
                .map(|(_, v)| v.as_str())
                .unwrap()
        };
        assert_eq!(row("Role"), "slave");
        assert_eq!(row("Initialized"), "yes");
        assert_eq!(row("Speed"), "400 kHz");
        assert_eq!(row("Address"), "0x45");
        assert_eq!(row("Transactions"), "12 (3 errors)");
        assert_eq!(row("Logic mode"), "register");
        assert_eq!(row("Register width"), "16 bits");
        assert_eq!(errors, 3);
        assert!(status_rows(&raw[..20]).is_err());
    }

    #[test]
    fn vcc_and_caps_rows_decode_sample_replies() {
        let vcc = [1u8, 0, 0xE8, 0x03, 0xC2, 0x0B, 0, 0, 0xC2, 0x0B];
        let rows = vcc_rows(&vcc).unwrap();
        assert_eq!(rows[0], ("Output", "yes".to_string()));
        assert_eq!(rows[2], ("Threshold", "1000 mV".to_string()));
        assert_eq!(rows[3], ("Measured", "3010 mV".to_string()));
        assert!(vcc_rows(&vcc[..9]).is_err());

        let mut caps = [0u8; 20];
        caps[0] = 1;
        caps[1] = 3;
        caps[2] = 2;
        caps[3] = 1;
        caps[4..8].copy_from_slice(&63u32.to_le_bytes());
        let rows = caps_rows(&caps).unwrap();
        assert_eq!(rows[0], ("Protocol", "1.3".to_string()));
        assert_eq!(rows[3], ("Features", "0x3F".to_string()));
    }
}
