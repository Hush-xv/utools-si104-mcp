//! Presentation: aligned text with color reserved for headings and field
//! labels. It vanishes when stdout is not a terminal or `NO_COLOR` is set.
//!
//! Everything a command shows goes through this module. `capture` collects
//! that output instead of showing it, and `document` turns what was
//! collected into the JSON that `--json` prints.

use colored::Colorize;
use serde_json::{json, Value};
use std::cell::RefCell;

/// The fields of one `key=value` line or of one titled block, in the order
/// they were shown.
pub struct Group {
    /// Of a block; `None` for a `key=value` line or a recorded value.
    pub title: Option<String>,
    pub fields: Vec<(String, Value)>,
}

/// What a command showed while its output was collected.
#[derive(Default)]
pub struct Captured {
    pub groups: Vec<Group>,
    /// Result lines that are not `key=value`: `ch2 reset`, an adapter line
    /// of `list`.
    pub results: Vec<String>,
    pub errors: Vec<String>,
    /// The `hint:` and `note:` lines.
    pub hints: Vec<String>,
    /// Raw device status values for automation; the displayed strings stay
    /// in the existing top-level fields for compatibility.
    pub device_error_codes: Option<DeviceErrorCodes>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceErrorCodes {
    pub device_code: i32,
    pub backend_code: i32,
    pub firmware_status: u16,
    pub completion_unknown: bool,
}

thread_local! {
    static COLLECTING: RefCell<Option<Captured>> = const { RefCell::new(None) };
}

/// Run `f` with what it shows collected instead of printed.
pub fn capture<T>(f: impl FnOnce() -> T) -> (T, Captured) {
    let previous = COLLECTING.with(|slot| slot.borrow_mut().replace(Captured::default()));
    // A panic inside `f` must not leave the next command collecting.
    struct Restore(Option<Captured>);
    impl Drop for Restore {
        fn drop(&mut self) {
            COLLECTING.with(|slot| *slot.borrow_mut() = std::mem::take(&mut self.0));
        }
    }
    let restore = Restore(previous);
    let value = f();
    let captured = COLLECTING.with(|slot| slot.borrow_mut().take().unwrap_or_default());
    drop(restore);
    (value, captured)
}

/// Change what is being collected; `None` when nothing is.
fn collect<T>(f: impl FnOnce(&mut Captured) -> T) -> Option<T> {
    COLLECTING.with(|slot| slot.borrow_mut().as_mut().map(f))
}

/// Whether output is being collected.
pub fn capturing() -> bool {
    COLLECTING.with(|slot| slot.borrow().is_some())
}

/// The fields of a result line or of a block, copied for the collection.
fn owned(fields: &[(&str, impl Clone + Into<Value>)]) -> Vec<(String, Value)> {
    fields
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone().into()))
        .collect()
}

/// `key=value  key=value`: the one-line result of a command.
pub fn kv(fields: &[(&str, String)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("  ")
}

/// A field value as the text output shows it: a string as it is, a list
/// spaced out.
pub fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(text).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    }
}

/// Print a result line; it also goes to the operation log.
pub fn result_line(text: &str) {
    if collect(|captured| captured.results.push(text.to_string())).is_some() {
        return;
    }
    println!("{text}");
    crate::journal::result(text);
}

pub fn result(fields: &[(&str, String)]) {
    let fields: Vec<(&str, Value)> = fields
        .iter()
        .map(|(key, value)| (*key, Value::String(value.clone())))
        .collect();
    result_json(&fields);
}

/// `result` with its values typed as the JSON document gives them: `scan`
/// lists its addresses as an array.
pub fn result_json(fields: &[(&str, Value)]) {
    if collect(|captured| {
        captured.groups.push(Group {
            title: None,
            fields: owned(fields),
        })
    })
    .is_some()
    {
        return;
    }
    let shown: Vec<(&str, String)> = fields
        .iter()
        .map(|(key, value)| (*key, text(value)))
        .collect();
    result_line(&kv(&shown));
}

/// Show only the stable suffix when identifying an adapter in the shell UI.
pub fn serial_hint(serial: &str) -> String {
    let suffix: String = serial
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("...{suffix}")
}

/// A titled block of aligned `Label: value` lines, one item per line, as
/// espflash's `board-info` prints a chip. The value column sits after the
/// widest label of the block.
pub fn block(title: Option<&str>, rows: &[(&str, String)]) {
    if collect(|captured| {
        captured.groups.push(Group {
            title: title.map(str::to_string),
            fields: owned(rows),
        })
    })
    .is_some()
    {
        return;
    }
    if let Some(title) = title {
        println!("{}", title.bold().cyan());
        println!("{}", "-".repeat(title.chars().count()).dimmed());
    }
    let width = rows
        .iter()
        .map(|(label, _)| label.chars().count() + 2)
        .max()
        .unwrap_or(0);
    for (label, value) in rows {
        let padding = " ".repeat(width.saturating_sub(label.chars().count()));
        println!("{}{padding}{value}", label.bold().cyan());
    }
    crate::journal::block(title, rows);
}

/// A value only the JSON document carries, where the text is laid out by
/// hand: `list`'s adapters, the runtime counters.
pub fn record(key: &str, value: Value) {
    collect(|captured| {
        captured.groups.push(Group {
            title: None,
            fields: vec![(key.to_string(), value)],
        })
    });
}

/// A line that goes with the output without being a result: a caption, the
/// advice under it, a blank line. Shown only: neither logged nor collected.
pub fn line(text: &str) {
    if capturing() {
        return;
    }
    println!("{text}");
}

/// `line`, on standard error.
pub fn stderr_line(text: &str) {
    if capturing() {
        return;
    }
    eprintln!("{text}");
}

/// Why part of `info --verbose` could not be read: shown with the rest of
/// the output, and one of the command's errors.
pub fn problem(text: &str) {
    if collect(|captured| captured.errors.push(text.to_string())).is_some() {
        return;
    }
    println!("{text}");
}

/// A result line shown dimmed (`aborted`).
pub fn result_dimmed(text: &str) {
    if collect(|captured| captured.results.push(text.to_string())).is_some() {
        return;
    }
    println!("{}", text.dimmed());
    crate::journal::result(text);
}

pub fn error(msg: &str) {
    error_report(msg, &[]);
}

/// An error, with the codes of a device error on the line under it.
pub fn error_report(msg: &str, codes: &[(&str, String)]) {
    let shown = collect(|captured| {
        captured.errors.push(msg.to_string());
        if !codes.is_empty() {
            captured.groups.push(Group {
                title: None,
                fields: owned(codes),
            });
        }
    })
    .is_none();
    crate::journal::error(msg);
    if shown {
        eprintln!("{} {msg}", "error:".red().bold());
        if !codes.is_empty() {
            eprintln!("       {}", kv(codes));
        }
    }
}

/// Keep the device's numeric codes typed in the structured error object.
pub fn device_error_codes(
    device_code: i32,
    backend_code: i32,
    firmware_status: u16,
    completion_unknown: bool,
) {
    collect(|captured| {
        captured.device_error_codes = Some(DeviceErrorCodes {
            device_code,
            backend_code,
            firmware_status,
            completion_unknown,
        });
    });
}

fn error_kind(exit_code: i32) -> &'static str {
    match exit_code {
        1 => "device",
        2 => "argument",
        130 => "interrupted",
        _ => "command",
    }
}

/// The stable response envelope shared by command results and failures.
pub fn status_document(ok: bool, exit_code: i32) -> Value {
    let mut top = serde_json::Map::new();
    top.insert("schema_version".into(), json!(1));
    top.insert("ok".into(), Value::Bool(ok));
    top.insert("exit_code".into(), Value::from(exit_code));
    if !ok {
        top.insert(
            "error".into(),
            json!({
                "kind": error_kind(exit_code),
                "messages": [],
            }),
        );
    }
    Value::Object(top)
}

/// A failure outside a captured command, such as clap or configuration.
pub fn error_document(kind: &str, message: &str, exit_code: i32, hints: &[String]) -> Value {
    let mut document = status_document(false, exit_code);
    document["error"]["kind"] = json!(kind);
    document["error"]["messages"] = json!([message]);
    document["errors"] = json!([message]);
    if !hints.is_empty() {
        document["hints"] = json!(hints);
    }
    document
}

/// Report a failure as text or as one structured JSON line.
pub fn report_error(
    kind: &str,
    message: &str,
    exit_code: i32,
    hints: &[String],
    json_output: bool,
) {
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] ui::report_error: kind={kind} exit={exit_code} json={json_output} hints={}",
        hints.len()
    );
    if json_output {
        crate::journal::error(
            message
                .lines()
                .next()
                .unwrap_or_default()
                .trim_start_matches("error: "),
        );
        println!("{}", error_document(kind, message, exit_code, hints));
    } else {
        error(message);
        for message_hint in hints {
            hint(message_hint);
        }
    }
}

pub fn hint(msg: &str) {
    if collect(|captured| captured.hints.push(msg.to_string())).is_some() {
        return;
    }
    eprintln!("{} {msg}", "hint:".yellow());
}

pub fn note(msg: &str) {
    if collect(|captured| captured.hints.push(msg.to_string())).is_some() {
        return;
    }
    eprintln!("{} {msg}", "note:".yellow());
}

/// xxd-style dump, 16 bytes per line, offsets starting at `base`.
pub fn hexdump(base: u32, data: &[u8]) {
    if capturing() {
        return;
    }
    for (i, chunk) in data.chunks(16).enumerate() {
        let mut hex = String::new();
        for (j, b) in chunk.iter().enumerate() {
            if j == 8 {
                hex.push(' ');
            }
            hex.push_str(&format!("{b:02x} "));
        }
        let ascii: String = chunk
            .iter()
            .map(|b| {
                if b.is_ascii_graphic() {
                    *b as char
                } else {
                    '.'
                }
            })
            .collect();
        println!("  {:04x}  {hex:<49}|{ascii}|", base + (i * 16) as u32);
    }
}

/// The JSON document of a command: `ok` and `exit_code`, then what it
/// showed. One group of fields sits at the top level, titled or not. With
/// more, the `key=value` lines stay there and each titled block is an
/// object under `blocks`, named after its title. A value is a number where
/// the command gave one (`size`, `found`); the rest is the text that was
/// shown (`3218 mV`), never guessed from digits: `11223344` is data.
pub fn document(captured: &Captured, ok: bool, exit_code: i32) -> Value {
    let single = captured.groups.len() == 1;
    let mut top = status_document(ok, exit_code)
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut blocks = serde_json::Map::new();
    for group in &captured.groups {
        let fields: serde_json::Map<String, Value> = group
            .fields
            .iter()
            .map(|(key, value)| (snake(key), value.clone()))
            .collect();
        match group.title.as_deref().filter(|_| !single) {
            Some(title) => {
                blocks.insert(snake(title), Value::Object(fields));
            }
            None => top.extend(fields),
        }
    }
    if !ok {
        let error = top
            .get_mut("error")
            .and_then(Value::as_object_mut)
            .expect("failed documents have an error object");
        error.insert("messages".into(), json!(captured.errors));
        if let Some(codes) = &captured.device_error_codes {
            error.insert("device_code".into(), json!(codes.device_code));
            error.insert("backend_code".into(), json!(codes.backend_code));
            error.insert("firmware_status".into(), json!(codes.firmware_status));
            error.insert("completion_unknown".into(), json!(codes.completion_unknown));
        }
    }
    if !blocks.is_empty() {
        top.insert("blocks".into(), Value::Object(blocks));
    }
    if !captured.results.is_empty() {
        top.insert("results".into(), json!(captured.results));
    }
    if !captured.errors.is_empty() {
        top.insert("errors".into(), json!(captured.errors));
    }
    if !captured.hints.is_empty() {
        top.insert("hints".into(), json!(captured.hints));
    }
    Value::Object(top)
}

/// `Register width` -> `register_width`: the key of a field in the JSON
/// document and on a line of `watch`. A key that is a word already
/// (`data_hex`) stays as it is.
pub fn snake(label: &str) -> String {
    label
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&str, &str)]) -> Vec<(String, Value)> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
            .collect()
    }

    #[test]
    fn captured_output_is_collected_and_nothing_is_shown() {
        let (value, captured) = capture(|| {
            result(&[("found", "1".into()), ("addresses", "0x42".into())]);
            result_line("ch2 reset");
            result_dimmed("aborted");
            block(Some("VCC"), &[("Measured", "3218 mV".into())]);
            record("adapters", json!([{ "bus": 1 }]));
            error("boom");
            hint("try this");
            note("and this");
            line("prose");
            stderr_line("more prose");
            hexdump(0, &[0, 1, 2, 3]);
            7
        });
        assert_eq!(value, 7);
        assert_eq!(captured.results, ["ch2 reset", "aborted"]);
        assert_eq!(captured.errors, ["boom"]);
        assert_eq!(captured.hints, ["try this", "and this"]);
        let titles: Vec<Option<&str>> = captured
            .groups
            .iter()
            .map(|group| group.title.as_deref())
            .collect();
        assert_eq!(titles, [None, Some("VCC"), None]);
        assert_eq!(
            captured.groups[0].fields,
            fields(&[("found", "1"), ("addresses", "0x42")])
        );
        assert_eq!(captured.groups[2].fields[0].0, "adapters");
        // Nothing is collected once the command is over.
        assert!(!capturing());
    }

    #[test]
    fn one_group_of_fields_is_the_top_level_of_the_document() {
        let captured = Captured {
            groups: vec![Group {
                title: Some("Configuration".into()),
                fields: vec![
                    ("data_hex".into(), json!("11223344")),
                    ("size".into(), json!(4)),
                ],
            }],
            ..Captured::default()
        };
        // Titled or not, one group goes to the top level. A number is one
        // because the command gave one; digits-only text is still text.
        assert_eq!(
            document(&captured, true, 0).to_string(),
            r#"{"data_hex":"11223344","exit_code":0,"ok":true,"schema_version":1,"size":4}"#
        );
        let captured = Captured {
            groups: vec![Group {
                title: None,
                fields: fields(&[("data_hex", "11223344")]),
            }],
            ..Captured::default()
        };
        assert_eq!(
            document(&captured, true, 0).to_string(),
            r#"{"data_hex":"11223344","exit_code":0,"ok":true,"schema_version":1}"#
        );
    }

    #[test]
    fn more_groups_put_their_blocks_under_blocks() {
        let captured = Captured {
            groups: vec![
                Group {
                    title: None,
                    fields: vec![
                        ("rx_hex".into(), json!("aabbccdd")),
                        ("rx_bytes".into(), json!(4)),
                    ],
                },
                Group {
                    title: Some("VCC".into()),
                    fields: fields(&[("Measured", "3218 mV"), ("Fail reason", "0")]),
                },
                Group {
                    title: Some("I2C channel 2".into()),
                    fields: fields(&[("Register width", "16 bits"), ("I/O modes", "0x3F")]),
                },
            ],
            ..Captured::default()
        };
        assert_eq!(
            document(&captured, true, 0).to_string(),
            r#"{"blocks":{"i2c_channel_2":{"i_o_modes":"0x3F","register_width":"16 bits"},"vcc":{"fail_reason":"0","measured":"3218 mV"}},"exit_code":0,"ok":true,"rx_bytes":4,"rx_hex":"aabbccdd","schema_version":1}"#
        );
    }

    #[test]
    fn a_failed_command_takes_its_errors_and_hints_into_the_document() {
        let captured = Captured {
            groups: vec![Group {
                title: None,
                fields: fields(&[
                    ("code", "-10 (device rejected the request)"),
                    ("completion_unknown", "true"),
                ]),
            }],
            results: vec!["found=1".into()],
            errors: vec!["[scan aborted at 0x50] nobody there".into()],
            hints: vec!["check the wiring".into()],
            device_error_codes: Some(DeviceErrorCodes {
                device_code: -10,
                backend_code: 0,
                firmware_status: 7,
                completion_unknown: true,
            }),
        };
        assert_eq!(
            document(&captured, false, 1).to_string(),
            r#"{"code":"-10 (device rejected the request)","completion_unknown":"true","error":{"backend_code":0,"completion_unknown":true,"device_code":-10,"firmware_status":7,"kind":"device","messages":["[scan aborted at 0x50] nobody there"]},"errors":["[scan aborted at 0x50] nobody there"],"exit_code":1,"hints":["check the wiring"],"ok":false,"results":["found=1"],"schema_version":1}"#
        );
        // An empty document still says how the command ended.
        assert_eq!(
            document(&Captured::default(), true, 0).to_string(),
            r#"{"exit_code":0,"ok":true,"schema_version":1}"#
        );
    }

    #[test]
    fn labels_become_keys_and_typed_values_stay_readable_as_text() {
        assert_eq!(snake("data_hex"), "data_hex");
        assert_eq!(snake("Bus rate (mode 3 only)"), "bus_rate_mode_3_only");
        assert_eq!(snake("I2C channel 0 status"), "i2c_channel_0_status");
        // A list is spaced out on screen and stays a list in the document.
        assert_eq!(text(&json!(["0x42", "0x50"])), "0x42 0x50");
        assert_eq!(text(&json!(3)), "3");
        assert_eq!(
            kv(&[
                ("found", text(&json!(1))),
                ("addresses", text(&json!(["0x42", "0x50"])))
            ]),
            "found=1  addresses=0x42 0x50"
        );
    }
}
