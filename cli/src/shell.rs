//! Interactive shell: line editing with completion, inline hints and syntax
//! highlighting for the clap command set, plus the shell-only words
//! (`help`, `clear`, `adapter`, `profile`, `channel`, `rate`, `addr`,
//! `exit`). The prompt shows the session channel and its role.

use std::borrow::Cow;
use std::io::IsTerminal;

use clap::{ArgAction, CommandFactory, Parser, ValueEnum};
use colored::Colorize;
use rustyline::completion::{extract_word, Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::{CmdKind, Highlighter};
use rustyline::hint::{Hint, Hinter};
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{CompletionType, Config, Context, Editor, Helper};

use crate::ui;
use crate::{Cli, Commands, Ctx};
use si104::{Device, UsbInfo, ALL_INTERFACES};

type Shell = Editor<ShellCompleter, DefaultHistory>;

/// Words that only exist inside the shell, with the one-line description
/// shown as a hint after the word.
const SHELL_WORDS: [(&str, &str); 11] = [
    ("help", "List commands; `help quickstart` shows examples"),
    ("clear", "Clear the screen"),
    (
        "adapter",
        "Show or set the session adapter, e.g. `adapter 1`",
    ),
    (
        "profile",
        "Show or set the session profile, e.g. `profile lab`",
    ),
    (
        "channel",
        "Switch to a channel, e.g. `channel 2`; alone, show the current one",
    ),
    (
        "rate",
        "Show the I2C bus rate, or set it, e.g. `rate 400k` or `rate 100000`",
    ),
    (
        "addr",
        "Show the target device address, or set it, e.g. `addr 0x45`",
    ),
    (
        "source",
        "Run the lines of a file in this session, e.g. `source init.si104`",
    ),
    ("sleep", "Wait, e.g. `sleep 200ms` or `sleep 1s`"),
    (
        "log",
        "Show where the operation log goes; `log off` pauses it, `log open` opens it",
    ),
    ("exit", "Leave the shell"),
];

/// ANSI styles for the input line. rustyline's Windows backend turns on VT
/// processing itself, and none of this is used when stdin is not a terminal.
const RESET: &str = "\x1b[0m";
const KNOWN: &str = "\x1b[1;32m"; // a complete command
const OPTION: &str = "\x1b[36m"; // an option that exists
const UNKNOWN: &str = "\x1b[31m"; // matches no command or option
const FAINT: &str = "\x1b[2m";

/// A completion candidate before filtering: sort key, replacement, display.
type SortKey = (String, String, String);

/// Completion, hints and highlighting driven by the clap definitions, so
/// they cannot drift from `--help`. The profile names come from the
/// configuration file and the addresses from the last scan: the only
/// candidates clap does not know.
struct ShellCompleter {
    profiles: Vec<String>,
}

impl Hinter for ShellCompleter {
    type Hint = ShellHint;

    fn hint(&self, line: &str, pos: usize, _ctx: &Context<'_>) -> Option<ShellHint> {
        (pos == line.len()).then(|| hint_for(line)).flatten()
    }
}

impl Highlighter for ShellCompleter {
    fn highlight<'l>(&self, line: &'l str, _pos: usize) -> Cow<'l, str> {
        if colored::control::SHOULD_COLORIZE.should_colorize() {
            Cow::Owned(highlight(line))
        } else {
            Cow::Borrowed(line)
        }
    }

    fn highlight_hint<'h>(&self, hint: &'h str) -> Cow<'h, str> {
        if colored::control::SHOULD_COLORIZE.should_colorize() {
            Cow::Owned(format!("{FAINT}{hint}{RESET}"))
        } else {
            Cow::Borrowed(hint)
        }
    }

    // The whole line can change color on every edit, so always re-highlight.
    fn highlight_char(&self, _line: &str, _pos: usize, _kind: CmdKind) -> bool {
        true
    }
}

impl Validator for ShellCompleter {}
impl Helper for ShellCompleter {}

/// Inline text after the cursor. `Complete` finishes the word being typed
/// and End or Right inserts it; `Info` only explains.
#[derive(Debug, PartialEq)]
enum ShellHint {
    Complete(String),
    Info(String),
}

impl Hint for ShellHint {
    fn display(&self) -> &str {
        match self {
            Self::Complete(text) | Self::Info(text) => text,
        }
    }

    fn completion(&self) -> Option<&str> {
        match self {
            Self::Complete(text) => Some(text),
            Self::Info(_) => None,
        }
    }
}

impl Completer for ShellCompleter {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &Context<'_>,
    ) -> Result<(usize, Vec<Pair>), ReadlineError> {
        Ok(complete(
            line,
            pos,
            &self.profiles,
            &crate::last_scan_addresses(),
        ))
    }
}

/// Whether `word` only exists inside the shell and takes no options.
fn is_shell_word(word: &str) -> bool {
    SHELL_WORDS
        .iter()
        .any(|(shell_word, _)| *shell_word == word)
}

/// Everything that can start a line: commands and shell words.
fn names() -> Vec<String> {
    let mut names: Vec<String> = Cli::command()
        .get_subcommands()
        .map(|c| c.get_name().to_string())
        .collect();
    names.extend(SHELL_WORDS.iter().map(|(word, _)| word.to_string()));
    names
}

/// The built clap command for `command` (or the top level), with global
/// arguments propagated.
fn spec(command: Option<&str>) -> clap::Command {
    let mut cmd = match command {
        None => Cli::command(),
        Some(name) => Cli::command()
            .find_subcommand(name)
            .cloned()
            .unwrap_or_else(Cli::command),
    };
    cmd.build();
    cmd
}

fn takes_value(arg: &clap::Arg) -> bool {
    matches!(arg.get_action(), ArgAction::Set | ArgAction::Append)
}

/// Long options of `command` as they are typed: `--flag`, or `--option=`
/// for one that takes a value. The shell-only words take none: clap would
/// only reject them.
fn option_texts(command: Option<&str>) -> Vec<String> {
    if command.is_some_and(is_shell_word) {
        return Vec::new();
    }
    spec(command)
        .get_arguments()
        .filter_map(|arg| {
            arg.get_long()
                .map(|long| (long.to_string(), takes_value(arg)))
        })
        .map(|(long, value)| {
            if value {
                format!("--{long}=")
            } else {
                format!("--{long}")
            }
        })
        .collect()
}

/// Values declared by a clap enum parser, if this option uses one.
fn enum_value_candidates(command: Option<&str>, option: &str) -> Option<Vec<String>> {
    let command = spec(command);
    let arg = command
        .get_arguments()
        .find(|arg| arg.get_long() == Some(option))?;
    let values = arg.get_value_parser().possible_values()?;
    Some(values.map(|value| value.get_name().to_string()).collect())
}

/// Values offered for options whose domain is small and fixed, or known
/// from the last scan.
fn value_candidates(command: Option<&str>, option: &str, addresses: &[String]) -> Vec<String> {
    if let Some(values) = enum_value_candidates(command, option) {
        return values;
    }
    match (command, option) {
        // What the last scan found: pick a device without typing its address.
        (_, "address") => addresses.to_vec(),
        (_, "channel") => ["0", "1", "2", "3"].map(str::to_string).to_vec(),
        (_, "rate") => ["100k", "400k", "1m"].map(str::to_string).to_vec(),
        (_, "interface") => ["0", "1", "2", "3", "4", "5"].map(str::to_string).to_vec(),
        (_, "mode") => ["0", "1", "2", "3"].map(str::to_string).to_vec(),
        (Some("spitx"), "bits") => ["8", "16", "32"].map(str::to_string).to_vec(),
        (Some("watch"), "interval") => ["200ms", "500ms", "1s"].map(str::to_string).to_vec(),
        (Some("scan"), "first") => ["0x08"].map(str::to_string).to_vec(),
        (Some("scan"), "last") => ["0x77"].map(str::to_string).to_vec(),
        _ => Vec::new(),
    }
}

fn command_names() -> Vec<SortKey> {
    Cli::command()
        .get_subcommands()
        .map(|c| {
            (
                c.get_name().to_string(),
                c.get_name().to_string(),
                c.get_name().to_string(),
            )
        })
        .collect()
}

/// The help listing, by function. The I2C group opens with the session
/// words every I2C command uses; a row is either a command (name and its
/// clap description) or a shell word (usage and description).
fn print_command_help() {
    let root = Cli::command();
    let command = |name: &str| {
        let about = root
            .find_subcommand(name)
            .and_then(|c| c.get_about())
            .map_or_else(String::new, ToString::to_string);
        (name.to_string(), about)
    };
    let word = |usage: &str, about: &str| (usage.to_string(), about.to_string());
    let mut groups: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "Getting started",
            ["config", "list", "info", "vcc"].map(&command).to_vec(),
        ),
        (
            "I2C",
            vec![
                word(
                    "channel [0-3]",
                    "Switch to a channel; alone, show the current one",
                ),
                word(
                    "rate [RATE]",
                    "Show the bus rate; with a value, set it (100k, 400k, 1m or Hz)",
                ),
                word(
                    "addr [ADDRESS]",
                    "Show the target device address; with a value, set it",
                ),
                command("i2c"),
                command("scan"),
                command("read"),
                command("write"),
                command("slave"),
                command("recover"),
                command("watch"),
            ],
        ),
        (
            "SPI",
            ["spi", "spitx", "spist", "spistop"].map(&command).to_vec(),
        ),
        ("Tools", vec![command("comp"), command("raw")]),
        (
            "Shell",
            vec![
                word("adapter [N|SERIAL|auto]", "Show or set the session adapter"),
                word("profile [NAME|none]", "Show or set the session profile"),
                word("source FILE", "Run the lines of a file in this session"),
                word("sleep DURATION", "Wait, e.g. `sleep 200ms` or `sleep 1s`"),
                word(
                    "log [on|off|open]",
                    "Show, pause, resume or open the operation log",
                ),
                word("clear", "Clear the screen"),
                word("exit", "Leave the shell (also `quit`, `q`)"),
                word("help [CMD|quickstart]", "List commands or usage examples"),
            ],
        ),
    ];
    // A command that is in no group is still listed.
    let listed: Vec<&str> = groups
        .iter()
        .flat_map(|(_, rows)| rows.iter().map(|(name, _)| name.as_str()))
        .collect();
    let other: Vec<(String, String)> = root
        .get_subcommands()
        .filter(|c| c.get_name() != "help" && !listed.contains(&c.get_name()))
        .map(|c| (c.get_name().to_string(), command(c.get_name()).1))
        .collect();
    if !other.is_empty() {
        groups.push(("Other", other));
    }

    println!("{}", "Commands".bold().cyan());
    for (title, rows) in groups {
        println!("\n{}", title.bold().yellow());
        let width = rows.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
        for (name, about) in rows {
            println!("  {name:<width$}  {about}");
        }
    }
    println!("\nUse `help <command>` for full options.");
}

fn print_quickstart() {
    let steps = [
        ("adapter", "List adapters; `adapter 1` selects one"),
        (
            "info",
            "Identify the adapter; add --verbose for channel status",
        ),
        ("vcc", "Check I2C pull-up supply before a scan"),
        ("channel 2", "Switch to I2C channel 2"),
        ("rate 400k", "Set the bus rate to 400 kHz"),
        ("scan", "List I2C addresses that acknowledge"),
        ("addr 0x45", "Talk to the device at 0x45 from now on"),
        ("read 0x20 4", "Read 4 bytes of register 0x20"),
        ("write 0x20 11223344", "Write register bytes"),
        (
            "spi --tx a55a --rx 2",
            "Check a D0-to-D1 loopback connection",
        ),
        (
            "watch read 0x20 4",
            "Repeat the read; show each change, Ctrl+C stops it",
        ),
        ("help <command>", "Show every option for one command"),
    ];
    let width = steps.iter().map(|(name, _)| name.len()).max().unwrap_or(0) + 2;
    println!("{}", "Quick start".bold().cyan());
    for (name, about) in steps {
        println!("  {name:<width$}{about}");
    }
    // No device at hand: with IIC0 wired to IIC2, channel 2 stands in for
    // one, and the master stays on channel 0.
    println!(
        "\n{}",
        "No device at hand: loop IIC0 to IIC2 and make channel 2 one"
            .bold()
            .cyan()
    );
    let loopback = [
        ("channel 2", "The far end becomes the session"),
        ("slave configure 0x42", "A slave at 0x42 on channel 2"),
        ("slave write cafebabe", "What a master will read from it"),
        ("channel 0", "Back to the near end"),
        ("addr 0x42", "Talk to that device"),
        ("scan", "finds 0x42"),
        ("read 0x20 4", "reads cafebabe"),
        (
            "write 0x20 11223344",
            "writes to it; `channel 2`, `slave read 4` returns that, read it before scanning",
        ),
    ];
    let width = loopback
        .iter()
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or(0)
        + 2;
    for (name, about) in loopback {
        println!("  {name:<width$}{about}");
    }
}

fn child_command_names(parent_name: &str) -> Vec<SortKey> {
    let root = Cli::command();
    let Some(mut parent) = root.find_subcommand(parent_name).cloned() else {
        return Vec::new();
    };
    parent.build();
    parent
        .get_subcommands()
        .map(|command| {
            (
                command.get_name().to_string(),
                command.get_name().to_string(),
                command.get_name().to_string(),
            )
        })
        .collect()
}

/// Pure completion logic, unit-tested: where the replacement starts, and
/// the candidates for the word being typed.
fn complete(
    line: &str,
    pos: usize,
    profiles: &[String],
    addresses: &[String],
) -> (usize, Vec<Pair>) {
    let (start, word) = extract_word(line, pos, None, |c| c == ' ' || c == '=');
    let before: Vec<&str> = line[..start].split_whitespace().collect();
    let command = before.first().copied();
    let mut texts: Vec<SortKey> = Vec::new();

    if word.starts_with("--") {
        // Long options of the command being typed. Value options complete
        // with a trailing `=`, so the next Tab offers their values.
        for text in option_texts(command) {
            texts.push((text.trim_end_matches('=').to_string(), text.clone(), text));
        }
    } else if let Some(name) = command {
        // A value for the option just before the cursor: `--opt ` or `--opt=`.
        let pending = before
            .last()
            .and_then(|t| t.strip_prefix("--"))
            .map(|o| o.trim_end_matches('='))
            .filter(|o| {
                option_texts(command)
                    .iter()
                    .any(|t| t == &format!("--{o}="))
            });
        match pending {
            Some(option) => {
                for v in value_candidates(command, option, addresses) {
                    texts.push((v.to_string(), v.to_string(), v.to_string()));
                }
            }
            // `help <COMMAND>`: offer the commands again.
            None if name == "help" => {
                texts.extend(command_names());
                texts.push((
                    "quickstart".into(),
                    "quickstart".into(),
                    "quickstart".into(),
                ));
            }
            None if name == "adapter" && before.len() == 1 => {
                texts.push(("auto".into(), "auto".into(), "auto".into()));
            }
            // `addr `: the devices the last scan found.
            None if name == "addr" && before.len() == 1 => {
                for value in addresses {
                    texts.push((value.clone(), value.clone(), value.clone()));
                }
            }
            None if name == "profile" && before.len() == 1 => {
                texts.push(("none".into(), "none".into(), "none".into()));
                for profile in profiles {
                    texts.push((profile.clone(), profile.clone(), profile.clone()));
                }
            }
            None if name == "channel" && before.len() == 1 => {
                for channel in 0..=3 {
                    let value = channel.to_string();
                    texts.push((value.clone(), value.clone(), value));
                }
            }
            None if name == "rate" && before.len() == 1 => {
                for value in ["100k", "400k", "1m"] {
                    texts.push((value.into(), value.into(), value.into()));
                }
            }
            None if name == "log" && before.len() == 1 => {
                for value in ["off", "on", "open"] {
                    texts.push((value.into(), value.into(), value.into()));
                }
            }
            None if name == "sleep" && before.len() == 1 => {
                for value in ["1s", "200ms"] {
                    texts.push((value.into(), value.into(), value.into()));
                }
            }
            // `watch `: the commands it may repeat.
            None if name == "watch" && before.len() == 1 => {
                for value in ["i2c", "read", "scan", "slave", "spi", "spist", "vcc"] {
                    texts.push((value.into(), value.into(), value.into()));
                }
            }
            // Nested clap commands, such as `config show`.
            None if before.len() == 1 => texts.extend(child_command_names(name)),
            None => {}
        }
    } else {
        texts.extend(command_names());
        for word in SHELL_WORDS.iter().map(|(word, _)| *word) {
            texts.push((word.to_string(), word.to_string(), word.to_string()));
        }
    }

    texts.retain(|(_, replacement, _)| replacement.starts_with(word));
    texts.sort();
    texts.dedup();
    (
        start,
        texts
            .into_iter()
            .map(|(_, replacement, display)| Pair {
                display,
                replacement,
            })
            .collect(),
    )
}

/// The unique candidate that `prefix` is a strict prefix of, without the
/// part already typed.
fn sole_prefix(prefix: &str, candidates: &[String]) -> Option<String> {
    let mut rest = candidates
        .iter()
        .filter(|c| c.starts_with(prefix) && c.as_str() != prefix);
    let first = rest.next()?;
    rest.next()
        .is_none()
        .then(|| first[prefix.len()..].to_string())
}

/// What a complete command does and which options it needs, shown after the
/// word is typed. rustyline appends the hint right after the line, so the
/// text carries its own leading space.
fn describe(typed: &str) -> Option<String> {
    if let Some((_, about)) = SHELL_WORDS.iter().find(|(word, _)| *word == typed) {
        return Some(format!(" {about}"));
    }
    let cmd = spec(Some(typed));
    if cmd.get_name() != typed {
        return None;
    }
    let mut text = format!(" {}", cmd.get_about()?);
    // `read` and `write` also take plain arguments in the shell, so the
    // options are not "required" there.
    let short_form = matches!(typed, "read" | "write");
    let required: Vec<String> = if short_form {
        Vec::new()
    } else {
        cmd.get_arguments()
            .filter(|a| a.is_required_set() && !a.is_global_set())
            .filter_map(|a| a.get_long().map(|long| format!("--{long}")))
            .collect()
    };
    if !required.is_empty() {
        text.push_str(&format!("   required: {}", required.join(" ")));
    }
    Some(text)
}

/// Pure hint logic, unit-tested.
fn hint_for(line: &str) -> Option<ShellHint> {
    let (start, word) = extract_word(line, line.len(), None, |c| c == ' ');
    let before: Vec<&str> = line[..start].split_whitespace().collect();
    let Some(typed) = before.first().copied() else {
        // Still typing the first word: offer the rest of the only match.
        return sole_prefix(word, &names()).map(ShellHint::Complete);
    };
    if word.starts_with("--") {
        // Still typing an option.
        return sole_prefix(word, &option_texts(Some(typed))).map(ShellHint::Complete);
    }
    // Exactly `<command> `: say what it does and what it needs.
    if before.len() == 1 && word.is_empty() {
        return describe(typed).map(ShellHint::Info);
    }
    None
}

/// Style of the first word: a complete command, or a typo. A word that is
/// still just a prefix stays unstyled.
fn command_style(word: &str, names: &[String]) -> Option<&'static str> {
    if names.iter().any(|n| n == word) {
        Some(KNOWN)
    } else if names.iter().any(|n| n.starts_with(word)) {
        None
    } else {
        Some(UNKNOWN)
    }
}

/// Style of an option word, including the `--option=value` form.
fn option_style(word: &str, options: &[String]) -> Option<&'static str> {
    if let Some((head, _)) = word.split_once('=') {
        let head = format!("{head}=");
        return if options.contains(&head) {
            Some(OPTION)
        } else {
            Some(UNKNOWN)
        };
    }
    if options.iter().any(|o| o.trim_end_matches('=') == word) {
        return Some(OPTION);
    }
    if options.iter().any(|o| o.starts_with(word)) {
        return None; // still typing
    }
    Some(UNKNOWN)
}

/// Pure highlighting logic, unit-tested: commands that exist in bold green,
/// options that exist in cyan, words that match nothing in red. Before the
/// command only the top-level options exist (`--serial`, `--profile`).
fn highlight(line: &str) -> String {
    let names = names();
    let top_options = option_texts(None);
    // The command's own options, once the command has been seen.
    let mut options: Option<Vec<String>> = None;
    let mut seen_command = false;
    // The next plain word is the value of a top-level option.
    let mut expect_value = false;
    let mut out = String::new();
    for piece in line.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        let style = if word.is_empty() {
            None
        } else if expect_value {
            expect_value = false;
            None
        } else if seen_command {
            if word.starts_with("--") {
                options
                    .as_deref()
                    .and_then(|options| option_style(word, options))
            } else {
                None
            }
        } else if word.starts_with("--") {
            expect_value = top_options.iter().any(|o| o == &format!("{word}="));
            option_style(word, &top_options)
        } else {
            // The first plain word is the command.
            seen_command = true;
            options = names
                .contains(&word.to_string())
                .then(|| option_texts(Some(word)));
            command_style(word, &names)
        };
        if let Some(style) = style {
            out.push_str(style);
        }
        out.push_str(word);
        if style.is_some() {
            out.push_str(RESET);
        }
        out.push_str(&piece[word.len()..]);
    }
    out
}

fn banner(ctx: &Ctx) {
    println!(
        "{}  USB-to-I2C/SPI Adapter Debug Shell",
        "SI104 CLI".bold().cyan()
    );
    println!();

    let mut rows = vec![
        (
            "Config",
            crate::config::in_effect().map_or_else(
                || "(not found; using built-in defaults)".to_string(),
                |path| path.display().to_string(),
            ),
        ),
        (
            "Profile",
            ctx.profile.as_deref().unwrap_or("(none)").to_string(),
        ),
        ("Adapter target", adapter_label(ctx.serial.as_deref())),
        (
            "I2C defaults",
            format!(
                "channel={} rate={}",
                ctx.channel,
                rate_label(ctx.mode, ctx.bus_hz)
            ),
        ),
        (
            "Log",
            crate::journal::path()
                .map_or_else(|| "(off)".to_string(), |path| path.display().to_string()),
        ),
    ];
    // What is on the adapter right now: which channel is a slave, and
    // whether the pull-up supply is on. Skipped when it cannot be opened.
    if let Ok(device) = Device::open(ctx.serial.as_deref(), ALL_INTERFACES, 3000) {
        let parts = crate::overview_parts(&device);
        rows.push(("Channels", parts[..4].join("  ")));
        rows.push(("VCC", parts[4].clone()));
    }
    ui::block(Some("Session"), &rows);
    match Device::enumerate() {
        Ok(list) if !list.is_empty() => {
            println!(
                "{}",
                format!("Adapters found: {}", list.len()).bold().cyan()
            );
            for (index, adapter) in list.iter().enumerate() {
                println!("  {:>2}. {}", index + 1, ui::serial_hint(&adapter.serial));
            }
            // The screen shows tails; the log keeps the full serials.
            let serials: Vec<&str> = list.iter().map(|a| a.serial.as_str()).collect();
            crate::journal::note(&format!("adapters {}", serials.join(" ")));
        }
        Ok(_) => println!(
            "  {}",
            "no SI104 adapter found; plug one in, then run `list`".yellow()
        ),
        Err(error) => {
            ui::note(&format!("could not enumerate SI104 adapters: {error}"));
            println!(
                "  {}",
                "adapter discovery failed; check USB access, then run `list`".yellow()
            );
        }
    }
    println!("Type `help quickstart` for examples, or `help` for grouped commands.");
    // Without a terminal on stdin there is no prompt to edit at: a pipe,
    // or Git Bash's mintty, which gives a native program no console.
    if std::io::stdin().is_terminal() {
        println!("Tab completes; Up/Down recall history; Ctrl+R searches; `exit` quits.");
    } else {
        println!("stdin is not a terminal: no prompt, completion or history; lines run as typed, `exit` quits.");
    }
}

/// The prompt shows what unqualified commands will act on. rustyline needs
/// both the plain and the styled form to place the cursor correctly.
fn prompt(ctx: &Ctx) -> (String, String) {
    prompt_with_color(ctx, colored::control::SHOULD_COLORIZE.should_colorize())
}

fn prompt_with_color(ctx: &Ctx, color: bool) -> (String, String) {
    let tail = ctx
        .serial
        .as_ref()
        .map(|s| format!("({})", s.get(s.len().saturating_sub(4)..).unwrap_or("")))
        .unwrap_or_default();
    // The role of the session channel as of the last status query: M =
    // master, S = slave; nothing while it could not be queried.
    let role = match ctx.role {
        Some(true) => " S",
        Some(false) => " M",
        None => "",
    };
    // What the next bare command acts on: the target device address, and a
    // rate other than the default.
    let addr = ctx
        .addr
        .map_or_else(String::new, |address| format!(" @{address:#04x}"));
    let rate = if ctx.mode == 0 {
        String::new()
    } else {
        format!(" {}", rate_label(ctx.mode, ctx.bus_hz))
    };
    let plain = format!("SI104{tail} iic {}{role}{addr}{rate}> ", ctx.channel);
    let styled = if color {
        format!(
            "\x1b[1;32mSI104\x1b[0m{tail} iic {}{role}{addr}{rate}> ",
            ctx.channel
        )
    } else {
        plain.clone()
    };
    (plain, styled)
}

/// Ask the adapter which role the session channel is in, so the prompt can
/// show it. A failed query clears the marker instead of guessing.
fn refresh_role(ctx: &mut Ctx) {
    ctx.role = Device::open(ctx.serial.as_deref(), ALL_INTERFACES, 3000)
        .ok()
        .and_then(|device| device.status(ctx.channel).ok())
        .filter(|raw| raw.len() >= 32)
        // Only an initialized slave is one: a reset leaves the role byte
        // set while the channel is free to use as a master.
        .map(|raw| raw[0] == 1 && raw[3] != 0);
}

/// Commands that can change the prompt's role without changing its target.
fn may_change_session_role(line: &str) -> bool {
    let first = line.split_whitespace().next();
    // Whatever the lines of a file did is looked at once it has run.
    if first == Some("source") {
        return true;
    }
    if !matches!(first, Some("slave" | "recover" | "adapter")) {
        return false;
    }
    let Ok(parts) = split_command_line(line) else {
        return false;
    };
    if parts.as_slice() == ["adapter", "auto"] {
        return true;
    }
    if first == Some("adapter") {
        return false;
    }
    let args = std::iter::once("si104").chain(parts.iter().map(String::as_str));
    matches!(
        Cli::try_parse_from(args).ok().and_then(|cli| cli.command),
        Some(Commands::Slave { .. } | Commands::I2cControl { .. })
    )
}

fn dispatch(parts: &[&str], ctx: &Ctx) {
    let parts: Vec<&str> = match parts.first() {
        Some(&"slave") => slave_args(parts).unwrap_or_else(|| parts.to_vec()),
        _ => parts.to_vec(),
    };
    let args = std::iter::once("si104").chain(parts.iter().copied());
    match Cli::try_parse_from(args) {
        Ok(cli) => {
            if crate::session_only(&cli).is_some() {
                return;
            }
            // A `--serial` on the command line wins over the shell's.
            let ctx = Ctx {
                serial: cli.serial.or_else(|| ctx.serial.clone()),
                ..ctx.clone()
            };
            match cli.command {
                // Completion scripts are for an external shell; in here they
                // would only scroll the session away.
                Some(Commands::Completions { shell }) => {
                    let name = shell
                        .to_possible_value()
                        .map_or_else(String::new, |value| value.get_name().to_string());
                    ui::hint(&format!(
                        "completion scripts go to stdout; run `si104 comp {name}` in a terminal"
                    ));
                }
                // A failed command must not take the shell down.
                Some(cmd) => {
                    let code = crate::run_reported(cmd, &ctx, ctx.json || cli.json);
                    if code != 0 {
                        crate::journal::exit(code);
                    }
                }
                // Options alone (`--serial X`) select nothing here.
                None => ui::hint("no command given; type `help` to list the commands"),
            }
        }
        Err(e) => {
            crate::clap_failure(e, parts.first().copied(), true);
        }
    }
}

/// Split shell input while keeping whitespace inside single or double quotes.
/// Backslashes remain literal so Windows paths are not changed.
fn split_command_line(line: &str) -> Result<Vec<String>, &'static str> {
    let mut parts = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for ch in line.chars() {
        match ch {
            '\'' | '"' if quote == Some(ch) => quote = None,
            '\'' | '"' if quote.is_none() => {
                quote = Some(ch);
                started = true;
            }
            c if c.is_whitespace() && quote.is_none() => {
                if started {
                    parts.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err("unterminated quote");
    }
    if started {
        parts.push(word);
    }
    Ok(parts)
}

/// Resolve an index only against this enumeration, then keep its serial in
/// the session so a later USB reorder cannot retarget a device. A serial is
/// taken in full, or as the `...XXXX` tail the screen shows when exactly
/// one adapter has it.
fn select_adapter<'a>(list: &'a [UsbInfo], choice: &str) -> Option<&'a UsbInfo> {
    if let Ok(index) = choice.parse::<usize>() {
        return index.checked_sub(1).and_then(|index| list.get(index));
    }
    // An empty serial is what libusb reports for an adapter another
    // program has open; it cannot be chosen by name.
    if choice.is_empty() {
        return None;
    }
    let wanted = choice.to_ascii_lowercase();
    let matching: Vec<&UsbInfo> = list
        .iter()
        .filter(|adapter| {
            !adapter.serial.is_empty() && adapter.serial.to_ascii_lowercase().ends_with(&wanted)
        })
        .collect();
    (matching.len() == 1).then(|| matching[0])
}

/// The rate as the session lines show it.
fn rate_label(mode: u8, bus_hz: u32) -> String {
    match mode {
        0 => "100 kHz".into(),
        1 => "400 kHz".into(),
        2 => "1 MHz".into(),
        _ if bus_hz.is_multiple_of(1_000) => format!("{} kHz (custom)", bus_hz / 1_000),
        _ => format!("{bus_hz} Hz (custom)"),
    }
}

fn rate_command(parts: &[&str], ctx: &mut Ctx) {
    match parts {
        [_] => println!("rate = {}", rate_label(ctx.mode, ctx.bus_hz)),
        [_, value] => match crate::util::parse_rate(value) {
            Ok((mode, bus_hz)) => {
                ctx.mode = mode;
                ctx.bus_hz = bus_hz;
                println!("rate = {}", rate_label(mode, bus_hz));
            }
            Err(message) => ui::error(&message),
        },
        _ => ui::error("usage: rate [RATE]"),
    }
}

/// `log` says where the operation log goes; `log off` and `log on` pause
/// and resume it; `log open` opens it in the default viewer.
fn log_command(parts: &[&str]) {
    let Some(path) = crate::journal::path() else {
        ui::error(
            "this session writes no log; start the shell with `si104 --log-file FILE` to keep one",
        );
        return;
    };
    match parts {
        [_] => println!(
            "log = {}{}",
            path.display(),
            if crate::journal::paused() {
                "  (paused)"
            } else {
                ""
            }
        ),
        [_, "off"] => {
            crate::journal::pause();
            println!("log paused; `log on` resumes it");
        }
        [_, "on"] => {
            crate::journal::resume();
            println!("log resumed: {}", path.display());
        }
        [_, "open"] => match open_in_viewer(&path) {
            Ok(()) => println!("opening {}", path.display()),
            Err(error) => ui::error(&format!("cannot open {}: {error}", path.display())),
        },
        _ => ui::error("usage: log [on|off|open]"),
    }
}

/// Open a file with the system's default viewer.
fn open_in_viewer(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let mut command = std::process::Command::new("cmd");
    // `start` takes a window title first; an empty one does.
    #[cfg(target_os = "windows")]
    command.args(["/C", "start", ""]);
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    command.arg(path).spawn().map(|_| ())
}

fn addr_command(parts: &[&str], ctx: &mut Ctx) {
    match parts {
        [_] => match ctx.addr {
            Some(address) => println!("addr = {address:#04x}"),
            None => println!("addr = (none); set one with `addr 0x45`"),
        },
        [_, value] => match crate::util::parse_int(value) {
            Ok(address) if address <= 0x7F => {
                ctx.addr = Some(address);
                println!("addr = {address:#04x}");
            }
            Ok(address) if address <= 0x3FF => ui::error(&format!(
                "{address:#04x} needs 10-bit addressing; this shell session is 7-bit (run the one-shot `si104 read --address {address:#x} --addr10` for that)"
            )),
            _ => ui::error("addr must be a device address, 0..0x7f, e.g. `addr 0x45`"),
        },
        _ => ui::error("usage: addr [ADDRESS]"),
    }
}

/// Whether the session has a target device address; otherwise says what
/// the short form takes, since a device address typed after `read` is taken
/// for a register, and how to set one.
fn has_addr(ctx: &Ctx, form: &str) -> bool {
    let missing = ctx.addr.is_none();
    if missing {
        ui::error(&format!(
            "{form} takes a register of the session device; no addr is set yet, set the device with `addr 0x50`"
        ));
    }
    !missing
}

/// Shell shorthand for `slave`: positionals in place of the one-shot flags,
/// so `slave configure 0x42`, `slave write cafebabe`, `slave read 4`,
/// `slave push cafe` and `slave pop 4` read like the other short forms.
/// Lines that start with a flag pass through untouched for clap to parse.
/// The short forms of the shell as the options they stand for: `read 0x20
/// 4` is `read --reg 0x20 --size 4`, `slave read 4` is `slave --action
/// read --size 4`. Anything else is given back as it is.
pub fn short_form<'a>(parts: &'a [&'a str]) -> Vec<&'a str> {
    match parts.first() {
        Some(&"read") => register_args(parts, "--size").unwrap_or_else(|| parts.to_vec()),
        Some(&"slave") => slave_args(parts).unwrap_or_else(|| parts.to_vec()),
        _ => parts.to_vec(),
    }
}

fn slave_args<'a>(parts: &'a [&'a str]) -> Option<Vec<&'a str>> {
    let [command, action, tail @ ..] = parts else {
        return None;
    };
    if action.starts_with("--") {
        return None;
    }
    let (value_option, takes_value) = match *action {
        "configure" => ("--addr", true),
        "write" | "push" => ("--data", true),
        "read" | "pop" => ("--size", false),
        _ => return None,
    };
    let mut args = vec![*command, "--action", *action];
    if takes_value {
        let value = tail.first()?;
        if value.starts_with("--") {
            return None;
        }
        args.extend([value_option, *value]);
        args.extend_from_slice(&tail[1..]);
    } else if let Some(size) = tail.first().filter(|value| !value.starts_with("--")) {
        args.extend(["--size", *size]);
        args.extend_from_slice(&tail[1..]);
    } else {
        args.extend_from_slice(tail);
    }
    Some(args)
}

/// Turn the leading positional values into clap options while keeping any
/// following options, such as `read 0x20 --size 4`.
fn register_args<'a>(parts: &'a [&'a str], value_option: &'static str) -> Option<Vec<&'a str>> {
    let [command, reg, tail @ ..] = parts else {
        return None;
    };
    if reg.starts_with("--") {
        return None;
    }
    let mut args = vec![*command, "--reg", *reg];
    let mut rest = tail;
    if let Some((value, remaining)) = rest.split_first() {
        if !value.starts_with("--") {
            args.extend([value_option, *value]);
            rest = remaining;
        }
    }
    args.extend_from_slice(rest);
    Some(args)
}

fn has_explicit_address(parts: &[&str]) -> bool {
    parts
        .iter()
        .any(|part| *part == "--address" || part.starts_with("--address="))
}

/// `read REG [SIZE]` and `write REG DATA`: the short forms of the register
/// commands, with the address coming from the session or `--address`.
fn read_command(parts: &[&str], ctx: &Ctx) {
    if parts.len() == 1 {
        return ui::error("usage: read REG [SIZE]");
    }
    let Some(args) = register_args(parts, "--size") else {
        return dispatch(parts, ctx);
    };
    if ctx.addr.is_some() || has_explicit_address(&args) {
        dispatch(&args, ctx);
    } else {
        has_addr(ctx, "read");
    }
}

fn write_command(parts: &[&str], ctx: &Ctx) {
    if parts.len() == 1 || (parts.len() == 2 && !parts[1].starts_with("--")) {
        return ui::error("usage: write REG DATA");
    }
    let Some(args) = register_args(parts, "--data") else {
        return dispatch(parts, ctx);
    };
    if ctx.addr.is_some() || has_explicit_address(&args) {
        dispatch(&args, ctx);
    } else {
        has_addr(ctx, "write");
    }
}

fn adapter_command(parts: &[&str], ctx: &mut Ctx) {
    if parts.len() > 2 {
        ui::error("usage: adapter [NUMBER|SERIAL|auto]");
        return;
    }
    if parts.get(1) == Some(&"auto") {
        ctx.serial_override = Some(None);
        ctx.serial = None;
        println!("adapter target = {}", adapter_label(ctx.serial.as_deref()));
        return;
    }
    let list = match Device::enumerate() {
        Ok(list) => list,
        Err(error) => {
            ui::error(&format!("cannot list adapters: {error}"));
            // The adapter itself was not reached, as `list` reports it.
            crate::journal::exit(1);
            return;
        }
    };
    if let Some(choice) = parts.get(1) {
        let Some(adapter) = select_adapter(&list, choice) else {
            ui::error(&format!(
                "adapter '{choice}' was not found; run `adapter` to list devices (the full serial, or its `...XXXX` tail, selects one)"
            ));
            return;
        };
        ctx.serial_override = Some(Some(adapter.serial.clone()));
        ctx.serial = Some(adapter.serial.clone());
        println!(
            "adapter selected: {}  bus {} device {}",
            ui::serial_hint(&adapter.serial),
            adapter.bus,
            adapter.address
        );
        return;
    }
    println!("adapter target = {}", adapter_label(ctx.serial.as_deref()));
    if list.is_empty() {
        ui::hint("no SI104 adapter found; plug one in, then run `adapter` again");
    }
    for (index, adapter) in list.iter().enumerate() {
        let current = ctx
            .serial
            .as_deref()
            .map_or(index == 0, |serial| serial == adapter.serial.as_str());
        let marker = if current { '*' } else { ' ' };
        println!(
            "  {marker} {:>2}. {}  {:04X}:{:04X}  bus {} device {}",
            index + 1,
            ui::serial_hint(&adapter.serial),
            adapter.vid,
            adapter.pid,
            adapter.bus,
            adapter.address
        );
    }
    println!("Use `adapter N` to select a device, or `adapter auto` for the first available.");
}

/// The adapter a line names; `auto` when the session has none selected.
fn adapter_label(serial: Option<&str>) -> String {
    serial.map_or_else(|| "auto (first available)".to_string(), ui::serial_hint)
}

/// `channel=..  rate=..  adapter=..` for a session or for one profile.
fn settings_line(channel: u32, mode: u8, bus_hz: u32, serial: Option<&str>) -> String {
    format!(
        "channel={channel}  rate={}  adapter={}",
        rate_label(mode, bus_hz),
        adapter_label(serial)
    )
}

fn print_profile(ctx: &Ctx) {
    println!(
        "profile = {}: {}",
        ctx.profile.as_deref().unwrap_or("(none)"),
        settings_line(ctx.channel, ctx.mode, ctx.bus_hz, ctx.serial.as_deref())
    );
}

/// Switch the session to a profile, or to the settings outside `[profiles]`
/// (`None`). An adapter chosen by hand is kept: `--serial` at startup, or
/// `adapter` in the shell, `adapter auto` included.
fn apply_profile(
    ctx: &mut Ctx,
    name: Option<&str>,
    config: &crate::config::Config,
) -> Result<crate::config::Settings, String> {
    let settings = config.resolve(name)?;
    ctx.profile = name.map(str::to_string);
    ctx.channel = settings.channel;
    ctx.mode = settings.mode;
    ctx.bus_hz = settings.bus_hz;
    ctx.serial = ctx
        .serial_override
        .clone()
        .unwrap_or_else(|| settings.serial.clone());
    Ok(settings)
}

fn profile_command(parts: &[&str], ctx: &mut Ctx, config: &crate::config::Config) {
    if parts.len() > 2 {
        ui::error("usage: profile [NAME|none]");
        return;
    }
    // `none` is the settings outside [profiles], unless a profile has that
    // name.
    let name = match parts.get(1) {
        Some(name) if *name != "none" || config.profiles.contains_key("none") => Some(*name),
        Some(_) => None,
        None => {
            print_profile(ctx);
            if config.profiles.is_empty() {
                ui::hint(
                    "no profiles are configured; define them as [profiles.<name>] sections in si104.toml",
                );
                return;
            }
            let width = config.profiles.keys().map(String::len).max().unwrap_or(0) + 2;
            for name in config.profiles.keys() {
                // Every profile was validated when the file was loaded.
                let Ok(settings) = config.resolve(Some(name)) else {
                    continue;
                };
                let marker = if ctx.profile.as_deref() == Some(name.as_str()) {
                    '*'
                } else {
                    ' '
                };
                println!(
                    "  {marker} {name:<width$}{}",
                    settings_line(
                        settings.channel,
                        settings.mode,
                        settings.bus_hz,
                        settings.serial.as_deref()
                    )
                );
            }
            println!("Use `profile NAME` to switch, or `profile none` for the settings outside [profiles].");
            return;
        }
    };
    match apply_profile(ctx, name, config) {
        Ok(settings) => {
            print_profile(ctx);
            if settings.serial != ctx.serial {
                ui::note(&format!(
                    "adapter {} was selected by hand and is kept",
                    adapter_label(ctx.serial.as_deref())
                ));
            }
        }
        Err(message) => ui::error(&message),
    }
}

/// What running one line led to: its exit code when it failed, and whether
/// it said `exit`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub code: Option<i32>,
    pub quit: bool,
}

/// Run one typed or scripted line and write its log line. A file run by
/// `source` goes through here line by line as well.
pub fn execute(line: &str, ctx: &mut Ctx, config: &crate::config::Config) -> Outcome {
    // Reading help and clearing the screen are not operations.
    let words: Vec<&str> = line.split_whitespace().collect();
    let logged = !matches!(words.first(), Some(&"help" | &"clear")) && !words.contains(&"--help");
    if logged {
        crate::journal::begin(line, Some(session_label(ctx)));
    }
    let quit = builtin(line, ctx, config);
    #[cfg(debug_assertions)]
    eprintln!("[debug] shell::execute: `{line}` logged={logged} quit={quit}");
    Outcome {
        // Every failed line ends the same way, whoever reported it.
        code: logged.then(crate::journal::finish).flatten(),
        quit,
    }
}

/// Handles the shell words and returns true when the shell should exit.
fn builtin(line: &str, ctx: &mut Ctx, config: &crate::config::Config) -> bool {
    let words = match split_command_line(line) {
        Ok(words) => words,
        Err(message) => {
            ui::error(message);
            return false;
        }
    };
    let parts: Vec<&str> = words.iter().map(String::as_str).collect();
    match parts.first().copied() {
        Some("exit" | "quit" | "q") if parts.len() == 1 => return true,
        Some(word @ ("exit" | "quit" | "q")) => ui::error(&format!("usage: {word}")),
        // Bare `help` lists the commands; `help <topic>` goes through clap.
        Some("help") if parts.len() == 1 => {
            print_command_help();
        }
        Some("help") if parts.get(1) == Some(&"quickstart") => {
            if parts.len() == 2 {
                print_quickstart();
            } else {
                ui::error("usage: help quickstart");
            }
        }
        // The loop that reads the lines clears the screen; a script has none.
        Some("clear") if parts.len() == 1 => {}
        Some("clear") => ui::error("usage: clear"),
        Some("adapter") => adapter_command(&parts, ctx),
        Some("profile") => profile_command(&parts, ctx, config),
        Some("rate") => rate_command(&parts, ctx),
        Some("addr") => addr_command(&parts, ctx),
        Some("log") => log_command(&parts),
        Some("source") => crate::script::source(&parts, ctx, config),
        Some("sleep") => crate::script::sleep(&parts),
        Some("read") => read_command(&parts, ctx),
        Some("write") => write_command(&parts, ctx),
        Some("channel") => match parts.as_slice() {
            [_] => println!("channel = {}", ctx.channel),
            [_, value] => match value.parse::<u32>() {
                Ok(channel) if channel <= 3 => {
                    ctx.channel = channel;
                    println!("channel = {channel}");
                }
                _ => ui::error("channel must be 0..3"),
            },
            _ => ui::error("usage: channel [0-3]"),
        },
        Some(_) => dispatch(&parts, ctx),
        None => {}
    }
    false
}

/// What unqualified commands act on, for the operation log.
fn session_label(ctx: &Ctx) -> String {
    let addr = ctx
        .addr
        .map_or_else(|| "-".to_string(), |addr| format!("{addr:#04x}"));
    format!(
        "iic {}, addr {addr}, {}",
        ctx.channel,
        rate_label(ctx.mode, ctx.bus_hz)
    )
}

/// Where the typed lines are kept between sessions, so Up recalls them.
/// None when the folder cannot be determined.
fn history_path() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("rs", "utools", "si104")
        .map(|dirs| dirs.data_local_dir().join("history"))
}

/// Why a history file could not be read or written, in English.
fn history_reason(error: &ReadlineError) -> String {
    match error {
        ReadlineError::Io(error) => crate::util::io_reason(error),
        error => error.to_string(),
    }
}

/// `keep_history` is false for `--no-log`, which leaves no file behind,
/// and for a shell whose lines come from a pipe: a script's lines are not
/// what Up should recall.
pub fn repl(mut ctx: Ctx, config: crate::config::Config, keep_history: bool) -> i32 {
    banner(&ctx);
    refresh_role(&mut ctx);
    let edit_config = Config::builder()
        .completion_type(CompletionType::List)
        .build();
    let mut rl: Shell = match Shell::with_config(edit_config) {
        Ok(rl) => rl,
        Err(e) => {
            ui::error(&format!("cannot start the line editor: {e}"));
            return 1;
        }
    };
    let mut history = keep_history.then(history_path).flatten().and_then(|path| {
        let ready = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map(|_| ())
            });
        match ready {
            Ok(()) => Some(path),
            Err(error) => {
                ui::note(&format!(
                    "input history is off: {}: {}",
                    path.display(),
                    crate::util::io_reason(&error)
                ));
                None
            }
        }
    });
    if let Some(path) = history.as_ref() {
        if let Err(error) = rl.load_history(path) {
            ui::note(&format!(
                "input history is off: {}: {}",
                path.display(),
                history_reason(&error)
            ));
            history = None;
        }
    }
    let profiles: Vec<String> = config.profiles.keys().cloned().collect();
    rl.set_helper(Some(ShellCompleter { profiles }));
    let piped = !std::io::stdin().is_terminal();
    loop {
        let (plain, styled) = prompt(&ctx);
        let line = match rl.readline(&(plain.as_str(), styled.as_str())) {
            Ok(line) => line,
            Err(ReadlineError::Interrupted) => {
                eprintln!("^C");
                continue;
            }
            Err(ReadlineError::Eof) => break,
            Err(e) => {
                ui::error(&format!("line editor: {e}"));
                return 1;
            }
        };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let _ = rl.add_history_entry(line.as_str());
        // Clearing the screen is no operation; the editor does it here.
        if line == "clear" {
            let _ = rl.clear_screen();
        }
        let previous_target = (ctx.serial.clone(), ctx.channel);
        let may_change_role = may_change_session_role(&line);
        let outcome = execute(&line, &mut ctx, &config);
        // Piped scripts read the marker; an interactive prompt hides it.
        if piped {
            if let Some(code) = outcome.code {
                eprintln!("{}", format!("(exit code {code})").dimmed());
            }
        }
        // Ctrl+C stopped the line that was running; the shell goes on.
        crate::interrupt::acknowledge();
        // Appended line by line: closing the window runs no cleanup, and a
        // second shell must not overwrite this one's input.
        if let Some(path) = history.as_ref() {
            if let Err(error) = rl.append_history(path) {
                ui::note(&format!(
                    "input history is off: {}: {}",
                    path.display(),
                    history_reason(&error)
                ));
                history = None;
            }
        }
        if outcome.quit {
            break;
        }
        if may_change_role || previous_target != (ctx.serial.clone(), ctx.channel) {
            refresh_role(&mut ctx);
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_index_is_saved_as_a_serial_across_reordering() {
        let first = UsbInfo {
            vid: 0x34b7,
            pid: 0xe481,
            bus: 1,
            address: 2,
            serial: "SI104-A".into(),
        };
        let second = UsbInfo {
            serial: "SI104-B".into(),
            ..first.clone()
        };
        let list = [first, second];
        let selected = select_adapter(&list, "2").unwrap().serial.clone();
        assert_eq!(selected, "SI104-B");
        assert_eq!(
            select_adapter(&[list[1].clone(), list[0].clone()], &selected)
                .unwrap()
                .serial,
            selected
        );
        assert!(select_adapter(&list, "0").is_none());
        assert!(select_adapter(&list, "3").is_none());
        // The tail the screen shows selects, when exactly one adapter has it.
        assert_eq!(select_adapter(&list, "-b").unwrap().serial, "SI104-B");
        assert!(
            select_adapter(&list, "SI104-").is_none(),
            "both end with it"
        );
        // An empty choice never matches, not even an adapter whose serial
        // could not be read.
        assert!(select_adapter(&list, "").is_none());
    }

    #[test]
    fn quoted_arguments_reach_clap_as_one_value() {
        assert_eq!(
            split_command_line("i2c --tx \"aa bb\" --address 0x42").unwrap(),
            ["i2c", "--tx", "aa bb", "--address", "0x42"]
        );
        assert_eq!(
            split_command_line("raw --payload 'aa bb'").unwrap()[2],
            "aa bb"
        );
        assert!(split_command_line("i2c --tx \"aa bb").is_err());
    }

    #[test]
    fn register_short_forms_accept_following_options() {
        let read = register_args(
            &["read", "0x20", "--size", "4", "--address", "0x45"],
            "--size",
        )
        .unwrap();
        assert_eq!(
            read,
            ["read", "--reg", "0x20", "--size", "4", "--address", "0x45"]
        );
        assert!(has_explicit_address(&read));
        assert!(Cli::try_parse_from(std::iter::once("si104").chain(read)).is_ok());

        let write = register_args(
            &["write", "0x20", "aabb", "--rate", "400k", "--address=0x45"],
            "--data",
        )
        .unwrap();
        assert_eq!(
            write,
            [
                "write",
                "--reg",
                "0x20",
                "--data",
                "aabb",
                "--rate",
                "400k",
                "--address=0x45"
            ]
        );
        assert!(has_explicit_address(&write));
        assert!(Cli::try_parse_from(std::iter::once("si104").chain(write)).is_ok());
        assert!(register_args(&["read", "--reg", "0x20"], "--size").is_none());
    }

    #[test]
    fn only_role_changing_commands_need_an_extra_status_query() {
        assert!(!may_change_session_role("help"));
        assert!(!may_change_session_role("scan"));
        assert!(!may_change_session_role("slave --action invalid"));
        assert!(may_change_session_role(
            "slave --channel 2 --action configure --addr 0x42"
        ));
        assert!(may_change_session_role(
            "recover --channel 2 --action reset"
        ));
        assert!(may_change_session_role("adapter auto"));
        assert!(!may_change_session_role("adapter"));
        // Whatever a file's lines did is looked at once it has run.
        assert!(may_change_session_role("source init.si104"));
    }

    /// (replacement start, replacements) for completing at the end of `line`.
    fn complete_at_end(line: &str) -> (usize, Vec<String>) {
        let (start, candidates) = complete(line, line.len(), &[], &[]);
        (
            start,
            candidates
                .into_iter()
                .map(|p| p.replacement)
                .collect::<Vec<_>>(),
        )
    }

    /// Replacements for completing at the end of `line` with these profiles.
    fn complete_at_end_with(line: &str, profiles: &[String]) -> Vec<String> {
        complete(line, line.len(), profiles, &[])
            .1
            .into_iter()
            .map(|p| p.replacement)
            .collect()
    }

    #[test]
    fn the_addresses_of_the_last_scan_are_offered() {
        let found = ["0x42".to_string(), "0x45".to_string()];
        let pick = |line: &str| {
            complete(line, line.len(), &[], &found)
                .1
                .into_iter()
                .map(|candidate| candidate.replacement)
                .collect::<Vec<_>>()
        };
        assert_eq!(pick("addr "), vec!["0x42", "0x45"]);
        assert_eq!(pick("addr 0x4"), vec!["0x42", "0x45"]);
        assert_eq!(pick("read --address="), vec!["0x42", "0x45"]);
        // Only `--address` takes a device; a register is free-form.
        assert_eq!(pick("read --reg 0x"), Vec::<String>::new());
        // With nothing scanned yet there is nothing to offer.
        assert_eq!(complete_at_end("addr ").1, Vec::<String>::new());
    }

    #[test]
    fn completes_shell_guides_and_session_values() {
        assert_eq!(complete_at_end("help qu").1, vec!["quickstart"]);
        assert_eq!(complete_at_end("adapter au").1, vec!["auto"]);
        assert_eq!(complete_at_end("channel ").1, vec!["0", "1", "2", "3"]);
        assert_eq!(complete_at_end("rate 4").1, vec!["400k"]);
        assert_eq!(complete_at_end("rate ").1, vec!["100k", "1m", "400k"]);
        assert_eq!(complete_at_end("log ").1, vec!["off", "on", "open"]);
        assert_eq!(complete_at_end("sleep ").1, vec!["1s", "200ms"]);
        // Profiles come from the configuration file; `none` is always offered.
        assert_eq!(complete_at_end("profile ").1, vec!["none"]);
        let profiles = ["fast".to_string(), "lab".to_string()];
        assert_eq!(
            complete_at_end_with("profile ", &profiles),
            vec!["fast".to_string(), "lab".to_string(), "none".to_string()]
        );
        assert_eq!(
            complete_at_end_with("profile l", &profiles),
            vec!["lab".to_string()]
        );
        // The shell-only words take no options.
        assert_eq!(complete_at_end("channel --").1, Vec::<String>::new());
        assert_eq!(complete_at_end("rate --").1, Vec::<String>::new());
        // `spi --bits` accepts 1..32; only the long send has a fixed set
        // (offered in text order).
        assert_eq!(complete_at_end("spi --bits=").1, Vec::<String>::new());
        assert_eq!(complete_at_end("spitx --bits=").1, vec!["16", "32", "8"]);
    }

    fn test_config() -> crate::config::Config {
        crate::config::Config::parse(
            "[connection]\nserial = \"SI104_BASE\"\n\n[i2c]\nchannel = 1\nmode = 0\n\n\
             [profiles.lab]\nserial = \"SI104_LAB\"\nchannel = 2\nmode = 3\nbus_hz = 250000\n\n\
             [profiles.fast]\nchannel = 0\nmode = 1\n",
        )
        .unwrap()
    }

    #[test]
    fn a_profile_sets_the_session_unless_the_adapter_was_chosen_by_hand() {
        let config = test_config();
        let mut ctx = Ctx::default();
        // Without a manual choice the profile's adapter is used, and a
        // profile without one inherits [connection].
        apply_profile(&mut ctx, Some("lab"), &config).unwrap();
        assert_eq!(ctx.profile.as_deref(), Some("lab"));
        assert_eq!((ctx.channel, ctx.mode, ctx.bus_hz), (2, 3, 250_000));
        assert_eq!(ctx.serial.as_deref(), Some("SI104_LAB"));
        apply_profile(&mut ctx, Some("fast"), &config).unwrap();
        assert_eq!(
            (ctx.profile.as_deref(), ctx.channel, ctx.mode),
            (Some("fast"), 0, 1)
        );
        assert_eq!(ctx.serial.as_deref(), Some("SI104_BASE"));
        // An adapter chosen by hand (`adapter N`, or --serial at startup)
        // is kept: only the channel and the rate follow the profile.
        ctx.serial_override = Some(Some("SI104_MINE".into()));
        ctx.serial = Some("SI104_MINE".into());
        apply_profile(&mut ctx, Some("lab"), &config).unwrap();
        assert_eq!(ctx.serial.as_deref(), Some("SI104_MINE"));
        assert_eq!(ctx.channel, 2);
        // So is `adapter auto`.
        ctx.serial_override = Some(None);
        apply_profile(&mut ctx, Some("lab"), &config).unwrap();
        assert_eq!(ctx.serial, None);
        // `none` is the settings outside [profiles].
        apply_profile(&mut ctx, None, &config).unwrap();
        assert_eq!(ctx.profile, None);
        assert_eq!((ctx.channel, ctx.mode, ctx.bus_hz), (1, 0, 100_000));
        // An unknown name changes nothing.
        apply_profile(&mut ctx, Some("fast"), &config).unwrap();
        let error = apply_profile(&mut ctx, Some("nope"), &config).unwrap_err();
        assert_eq!(
            error,
            "unknown profile 'nope'; available profiles: fast, lab"
        );
        assert_eq!((ctx.profile.as_deref(), ctx.channel), (Some("fast"), 0));
    }

    #[test]
    fn rate_word_shows_or_sets_the_session_rate() {
        assert_eq!(rate_label(1, 100_000), "400 kHz");
        assert_eq!(rate_label(3, 250_000), "250 kHz (custom)");
        assert_eq!(rate_label(3, 123_456), "123456 Hz (custom)");
        let mut ctx = Ctx::default();
        rate_command(&["rate", "400k"], &mut ctx);
        assert_eq!((ctx.mode, ctx.bus_hz), (1, 400_000));
        // Plain digits are Hz; a preset in Hz is still the preset.
        rate_command(&["rate", "100000"], &mut ctx);
        assert_eq!((ctx.mode, ctx.bus_hz), (0, 100_000));
        // Out of range leaves the rate alone.
        rate_command(&["rate", "9k"], &mut ctx);
        assert_eq!((ctx.mode, ctx.bus_hz), (0, 100_000));
    }

    #[test]
    fn addr_word_sets_the_address_the_short_forms_use() {
        let mut ctx = Ctx::default();
        assert!(!has_addr(&ctx, "read"));
        addr_command(&["addr", "0x45"], &mut ctx);
        assert_eq!(ctx.addr, Some(0x45));
        assert!(has_addr(&ctx, "write"));
        // Out of range leaves the address alone.
        addr_command(&["addr", "0x400"], &mut ctx);
        assert_eq!(ctx.addr, Some(0x45));
        // 10-bit-only values are refused in a 7-bit session, address untouched.
        addr_command(&["addr", "0x99"], &mut ctx);
        assert_eq!(ctx.addr, Some(0x45));
    }

    #[test]
    fn slave_positionals_translate_to_flags() {
        assert_eq!(
            slave_args(&["slave", "configure", "0x42"]).unwrap(),
            vec!["slave", "--action", "configure", "--addr", "0x42"]
        );
        assert_eq!(
            slave_args(&["slave", "write", "cafebabe"]).unwrap(),
            vec!["slave", "--action", "write", "--data", "cafebabe"]
        );
        assert_eq!(
            slave_args(&["slave", "read", "4"]).unwrap(),
            vec!["slave", "--action", "read", "--size", "4"]
        );
        assert_eq!(
            slave_args(&["slave", "pop"]).unwrap(),
            vec!["slave", "--action", "pop"]
        );
        // Flag-style lines pass through untouched.
        assert!(slave_args(&["slave", "--action", "configure", "--addr", "0x42"]).is_none());
    }

    /// (insertable, shown text) of the hint for `line`.
    fn hint(line: &str) -> Option<(bool, String)> {
        match hint_for(line) {
            None => None,
            Some(ShellHint::Complete(text)) => Some((true, text)),
            Some(ShellHint::Info(text)) => Some((false, text)),
        }
    }

    #[test]
    fn completes_command_prefixes() {
        assert_eq!(complete_at_end("sc"), (0, vec!["scan".to_string()]));
        assert_eq!(
            complete_at_end("spi").1,
            vec!["spi", "spist", "spistop", "spitx"]
        );
        assert_eq!(complete_at_end("config sh").1, vec!["show"]);
        assert_eq!(complete_at_end("hel"), (0, vec!["help".to_string()]));
        // `list` and `log` share the prefix `l`.
        assert_eq!(complete_at_end("l").1, vec!["list", "log"]);
    }

    #[test]
    fn completes_long_options_from_clap() {
        assert_eq!(
            complete_at_end("scan --ch"),
            (5, vec!["--channel=".to_string()])
        );
        // Sorted by option name, so `--reg` precedes `--reg16` even though
        // value options complete with a trailing `=`.
        assert_eq!(complete_at_end("read --reg").1, vec!["--reg=", "--reg16"]);
        assert_eq!(complete_at_end("--se"), (0, vec!["--serial=".to_string()]));
    }

    #[test]
    fn completes_fixed_values_after_a_value_option() {
        assert_eq!(
            complete_at_end("slave --action p"),
            (15, vec!["pop".to_string(), "push".to_string()])
        );
        assert_eq!(
            complete_at_end("slave --slave-mode="),
            (
                19,
                vec![
                    "mailbox".to_string(),
                    "raw".to_string(),
                    "register".to_string()
                ]
            )
        );
        assert_eq!(
            complete_at_end("recover --action ").1,
            vec!["abort", "reset"]
        );
        // The rate presets, in the order the tuple sort leaves them.
        assert_eq!(
            complete_at_end("scan --rate ").1,
            ["100k", "1m", "400k"].map(String::from).to_vec()
        );
    }

    #[test]
    fn flags_and_free_form_values_offer_nothing() {
        // `--reg16` takes no value, so the next word is not an option value.
        // (The offsets are the line lengths: rustyline reports no word start
        // for a one-character word.)
        assert_eq!(complete_at_end("read --reg16 x"), (13, vec![]));
        // Addresses are free-form.
        assert_eq!(complete_at_end("read --address 0x"), (15, vec![]));
    }

    #[test]
    fn hint_offers_the_rest_of_an_unambiguous_word() {
        assert_eq!(hint("sc"), Some((true, "an".to_string())));
        assert_eq!(hint("li"), Some((true, "st".to_string())));
        assert_eq!(hint("read --addre"), Some((true, "ss=".to_string())));
        // Several commands start with `s` or `l`; `--addr` and `--reg` are ambiguous.
        assert_eq!(hint("s"), None);
        assert_eq!(hint("l"), None);
        assert_eq!(hint("read --addr"), None);
        assert_eq!(hint("read --reg"), None);
    }

    #[test]
    fn hint_explains_a_complete_command() {
        let scan = hint("scan ").expect("scan has a hint");
        assert!(!scan.0, "an explanation is not insertable");
        assert!(scan.1.starts_with(" Probe 7-bit addresses"), "{}", scan.1);
        // `read` takes plain arguments in the shell, so no option is called
        // required.
        let read = hint("read ").expect("read has a hint").1;
        assert!(read.contains("`read REG [SIZE]`"), "{read}");
        assert!(!read.contains("required"), "{read}");
        // No hint while typing arguments or values.
        assert_eq!(hint("scan --channel "), None);
        assert_eq!(hint(""), None);
    }

    #[test]
    fn highlight_colors_typed_words() {
        // Still typing: left alone.
        assert_eq!(highlight("sc"), "sc");
        assert_eq!(highlight("scan --ch"), format!("{KNOWN}scan{RESET} --ch"));
        assert_eq!(highlight("scan "), format!("{KNOWN}scan{RESET} "));
        assert_eq!(highlight("scna "), format!("{UNKNOWN}scna{RESET} "));
        assert_eq!(
            highlight("scan --chanel 0 "),
            format!("{KNOWN}scan{RESET} {UNKNOWN}--chanel{RESET} 0 ")
        );
        assert_eq!(
            highlight("scan --channel=9 "),
            format!("{KNOWN}scan{RESET} {OPTION}--channel=9{RESET} ")
        );
        // Options before the command are the top-level ones, not commands.
        assert_eq!(
            highlight("--serial=SI1 scan --chanel 1 "),
            format!("{OPTION}--serial=SI1{RESET} {KNOWN}scan{RESET} {UNKNOWN}--chanel{RESET} 1 ")
        );
        assert_eq!(
            highlight("--serial  SI1 scan "),
            format!("{OPTION}--serial{RESET}  SI1 {KNOWN}scan{RESET} ")
        );
        assert_eq!(
            highlight("--profile lab "),
            format!("{OPTION}--profile{RESET} lab ")
        );
        assert_eq!(
            highlight("--bogus scan "),
            format!("{UNKNOWN}--bogus{RESET} {KNOWN}scan{RESET} ")
        );
        // A shell-only word takes no options, so an option after it is unknown.
        assert_eq!(
            highlight("channel --bogus 2 "),
            format!("{KNOWN}channel{RESET} {UNKNOWN}--bogus{RESET} 2 ")
        );
        // Whitespace other than a space separates words too.
        assert_eq!(highlight("scan\t--ch"), format!("{KNOWN}scan{RESET}\t--ch"));
    }

    #[test]
    fn two_live_sessions_keep_each_others_typed_lines() {
        let path = std::env::temp_dir().join(format!("si104-history-{}", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let config = Config::builder()
            .completion_type(CompletionType::List)
            .build();
        let mut first: Shell = Shell::with_config(config.clone()).unwrap();
        let mut second: Shell = Shell::with_config(config.clone()).unwrap();
        first.load_history(&path).unwrap();
        second.load_history(&path).unwrap();
        first.add_history_entry("rate 250k").unwrap();
        first.append_history(&path).unwrap();
        second.add_history_entry("scan").unwrap();
        second.append_history(&path).unwrap();

        let mut next: Shell = Shell::with_config(config).unwrap();
        next.load_history(&path).unwrap();
        let lines: Vec<&str> = next.history().iter().map(String::as_str).collect();
        let _ = std::fs::remove_file(&path);
        assert_eq!(lines, ["rate 250k", "scan"]);
    }

    #[test]
    fn prompt_shows_the_session_context() {
        assert_eq!(prompt_with_color(&Ctx::default(), true).0, "SI104 iic 0> ");
        let ctx = Ctx {
            channel: 2,
            serial: Some("SI104153906582285140C0AD3CE4B6D8B21F0".into()),
            role: Some(true),
            ..Ctx::default()
        };
        let (plain, styled) = prompt_with_color(&ctx, true);
        assert_eq!(plain, "SI104(21F0) iic 2 S> ");
        assert_eq!(styled, "\x1b[1;32mSI104\x1b[0m(21F0) iic 2 S> ");
        assert_eq!(prompt_with_color(&ctx, false).1, plain);
        // The target device address and a rate other than the default show
        // in the prompt.
        let ctx = Ctx {
            channel: 1,
            addr: Some(0x45),
            mode: 1,
            role: Some(false),
            ..Ctx::default()
        };
        assert_eq!(
            prompt_with_color(&ctx, true).0,
            "SI104 iic 1 M @0x45 400 kHz> "
        );
    }
}
