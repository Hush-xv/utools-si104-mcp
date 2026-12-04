//! Presentation: aligned text with color reserved for headings and field
//! labels. It vanishes when stdout is not a terminal or `NO_COLOR` is set.

use colored::Colorize;

/// `key=value  key=value`: the one-line result of a command.
pub fn kv(fields: &[(&str, String)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("  ")
}

/// Print a result line; it also goes to the operation log.
pub fn result_line(text: &str) {
    println!("{text}");
    crate::journal::result(text);
}

/// Print a `key=value` result line, and log it.
pub fn result(fields: &[(&str, String)]) {
    result_line(&kv(fields));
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

pub fn error(msg: &str) {
    eprintln!("{} {msg}", "error:".red().bold());
    crate::journal::error(msg);
}

pub fn hint(msg: &str) {
    eprintln!("{} {msg}", "hint:".yellow());
}

pub fn note(msg: &str) {
    eprintln!("{} {msg}", "note:".yellow());
}

/// xxd-style dump, 16 bytes per line, offsets starting at `base`.
pub fn hexdump(base: u32, data: &[u8]) {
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
