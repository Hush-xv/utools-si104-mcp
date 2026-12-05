//! `watch`: repeat a read-only command and show each change in what it
//! returns. A sample runs the command with its output collected
//! (`ui::capture`), so the same checks and the same device path apply and
//! nothing is printed or logged per sample: a change is.

use crate::interrupt;
use crate::journal;
use crate::run as run_command;
use crate::ui::{self, Captured};
use crate::{bad_arg, clap_failure, session_only, Cli, CmdResult, Commands, Ctx};
use clap::Parser;
use serde_json::{json, Value};
use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

/// Between two samples, unless `--interval` says otherwise.
const DEFAULT_INTERVAL: Duration = Duration::from_millis(500);

/// Fields that move with the sampling itself or on their own: the rail's
/// ADC reading jitters, and every transfer counts. A change in them is not
/// a change in what the device does, so they are left out of the compare.
const SELF_MOVED: [&str; 4] = ["measured", "adc", "transactions", "events"];

/// Bold yellow (the color of a `hint:`) around what changed; red for an
/// error.
const CHANGED: &str = "\x1b[1;33m";
const FAILED: &str = "\x1b[1;31m";
const RESET: &str = "\x1b[0m";

/// Clears the line under the cursor, where the latest sample is rewritten.
const CLEAR_LINE: &str = "\x1b[2K";

/// That line is kept within the narrowest terminal still around (80
/// columns), because a line that wraps cannot be erased in place. The
/// change lines hold all of the data.
const LIVE_WIDTH: usize = 79;

/// The options typed after the command, and the command without them.
type AfterCommand<'a> = (Option<Duration>, Option<u64>, Vec<&'a str>);

fn bad_arg_output(message: String, json_output: bool) -> CmdResult<()> {
    #[cfg(debug_assertions)]
    eprintln!("[debug] watch::bad_arg_output: json={json_output} message={message}");
    if json_output {
        ui::report_error(
            "argument",
            &format!("invalid argument: {message}"),
            2,
            &[],
            true,
        );
        Err(2)
    } else {
        Err(bad_arg(message))
    }
}

/// `--interval DURATION` and `--count N` typed after the command. They are
/// clap's options of `watch` too, for before the command; typed after it,
/// they win. The rest is the command.
fn options<'a>(tail: &'a [&'a str]) -> Result<AfterCommand<'a>, String> {
    let (mut interval, mut count, mut command) = (None, None, Vec::new());
    let mut args = tail.iter().copied();
    while let Some(arg) = args.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name @ ("--interval" | "--count"), value)) => (name, Some(value)),
            _ => (arg, None),
        };
        match name {
            "--interval" | "--count" => {
                let value = match inline.or_else(|| args.next()) {
                    Some(value) if !value.starts_with("--") => value,
                    _ => {
                        return Err(format!(
                            "{name} needs a value, e.g. `{}`",
                            if name == "--interval" {
                                "--interval 200ms"
                            } else {
                                "--count 10"
                            }
                        ));
                    }
                };
                if name == "--interval" {
                    interval = Some(
                        crate::util::parse_duration(value)
                            .map_err(|message| format!("--interval {value}: {message}"))?,
                    );
                } else {
                    count = Some(value.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(
                        || format!("--count needs a number of samples of at least 1, got {value}"),
                    )?);
                }
            }
            other => command.push(other),
        }
    }
    Ok((interval, count, command))
}

/// What `watch` may not repeat: anything but the commands that only read.
/// Named, so the error can say what was asked for.
fn refused(cmd: &Commands) -> Option<&'static str> {
    match cmd {
        Commands::ReadRegs { .. } | Commands::Scan { .. } | Commands::SpiStatus => None,
        // A transfer reads only with nothing to write: `--tx` goes to the
        // wire on every sample. `read` watches a register through its
        // pointer.
        Commands::I2c { tx, rx, .. } if *rx > 0 && tx.is_none() => None,
        Commands::Spi { tx, rx, .. } if *rx > 0 && tx.is_none() => None,
        Commands::Vcc {
            on: false,
            off: false,
            persist: false,
            ..
        } => None,
        Commands::I2c { tx: Some(_), .. } => Some("i2c with --tx"),
        Commands::Spi { tx: Some(_), .. } => Some("spi with --tx"),
        Commands::I2c { .. } => Some("i2c without --rx"),
        Commands::Spi { .. } => Some("spi without --rx"),
        Commands::Vcc { .. } => Some("vcc with --on or --off"),
        Commands::Slave {
            action: _action, ..
        } => {
            #[cfg(debug_assertions)]
            eprintln!(
                "[debug] watch::refused: action={_action:?} result=refused (may consume buffered data or reconfigure channel)"
            );
            Some("slave read, write, push, pop or configure")
        }
        _ => Some("that command"),
    }
}

/// One sample of the watched command: what it returned, or why it failed.
#[derive(Debug, PartialEq)]
enum Sample {
    Fields(Vec<(String, Value)>),
    Failed(String),
}

impl Sample {
    fn new(captured: &Captured, code: Option<i32>) -> Self {
        match code {
            // Named as the JSON document names them, block labels included.
            None => Self::Fields(
                captured
                    .groups
                    .iter()
                    .flat_map(|group| group.fields.iter())
                    .map(|(key, value)| (ui::snake(key), value.clone()))
                    .collect(),
            ),
            Some(_) => Self::Failed(if captured.errors.is_empty() {
                "the command failed".to_string()
            } else {
                captured.errors.join("; ")
            }),
        }
    }

    /// What makes this sample another one: every field but the ones that
    /// move by themselves.
    fn key(&self) -> String {
        match self {
            Self::Fields(fields) => fields
                .iter()
                .filter(|(key, _)| !SELF_MOVED.contains(&key.as_str()))
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join("  "),
            Self::Failed(text) => format!("error: {text}"),
        }
    }

    fn same_as(&self, other: &Sample) -> bool {
        self.key() == other.key()
    }
}

/// `key=value  key=value` of a sample, with what differs from `previous`
/// between `mark`'s two ends: the changed bytes of a hex field, changed
/// ones next to each other together; any other changed value whole. An
/// error is marked whole.
fn render(sample: &Sample, previous: Option<&Sample>, mark: Option<(&str, &str)>) -> String {
    let (start, end) = mark.unwrap_or(("", ""));
    let before = |key: &str| match previous {
        Some(Sample::Fields(fields)) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| ui::text(value)),
        _ => None,
    };
    match sample {
        Sample::Failed(text) => format!("{start}error: {text}{end}"),
        Sample::Fields(fields) => fields
            .iter()
            .map(|(key, value)| {
                let text = ui::text(value);
                let Some(was) = before(key) else {
                    return format!("{key}={text}");
                };
                if was == text {
                    return format!("{key}={text}");
                }
                if key.ends_with("_hex") && was.len() == text.len() && text.len().is_multiple_of(2)
                {
                    let mut marked = String::new();
                    let mut open = false;
                    for (new, was) in text.as_bytes().chunks(2).zip(was.as_bytes().chunks(2)) {
                        let differs = new != was;
                        if differs && !open {
                            marked.push_str(start);
                            open = true;
                        } else if !differs && open {
                            marked.push_str(end);
                            open = false;
                        }
                        marked.push_str(&String::from_utf8_lossy(new));
                    }
                    if open {
                        marked.push_str(end);
                    }
                    format!("{key}={marked}")
                } else if text.is_empty() {
                    // Nothing to put the marks around.
                    format!("{key}=")
                } else {
                    format!("{key}={start}{text}{end}")
                }
            })
            .collect::<Vec<_>>()
            .join("  "),
    }
}

/// `200ms`, `1s`, `1.5s`: an interval as it is said.
fn spelled(duration: Duration) -> String {
    let ms = duration.as_millis();
    if ms.is_multiple_of(1000) {
        format!("{}s", ms / 1000)
    } else {
        format!("{ms}ms")
    }
}

/// The latest sample as it stands on its own line, cut to the room left
/// once the counters are on it.
fn live_line(time: &str, text: &str, samples: u64, changes: u64, errors: u64) -> String {
    let counters = format!("  samples={samples} changes={changes} errors={errors}");
    let room = LIVE_WIDTH.saturating_sub(time.chars().count() + 2 + counters.chars().count());
    let shown = if text.chars().count() > room {
        let keep = room.saturating_sub(3);
        format!("{}...", text.chars().take(keep).collect::<String>())
    } else {
        text.to_string()
    };
    format!("{time}  {shown}{counters}")
}

/// `watch`: what follows the word on its line, as `rest` gives it.
pub fn run(
    interval: Option<Duration>,
    count: Option<u64>,
    rest: &[String],
    ctx: &Ctx,
) -> CmdResult<()> {
    let json_requested = ctx.json || rest.iter().any(|part| part.as_str() == "--json");
    let tail: Vec<&str> = rest.iter().map(String::as_str).collect();
    let (after_interval, after_count, command) = match options(&tail) {
        Ok(options) => options,
        Err(message) => return bad_arg_output(message, json_requested),
    };
    let interval = after_interval.or(interval).unwrap_or(DEFAULT_INTERVAL);
    let count = after_count.or(count);
    let cli = Cli::try_parse_from(std::iter::once("si104").chain(command.iter().copied()))
        .map_err(|error| clap_failure(error, command.first().copied(), true, json_requested))?;
    // What `watch` repeats is the command, options of the run included:
    // those go before the word.
    if cli.log || cli.no_log || cli.log_file.is_some() {
        return bad_arg_output(
            "--log, --log-file and --no-log are not part of the command `watch` repeats: type them before `watch` (`si104 --log-file run.log watch read ...`), or set them when the shell starts".into(),
            json_requested,
        );
    }
    if let Some(code) = session_only(&cli, json_requested || cli.json) {
        return Err(code);
    }
    let Some(cmd) = cli.command else {
        return bad_arg_output(
            "watch needs the command to repeat, e.g. `watch read 0x20 4`".into(),
            json_requested,
        );
    };
    if let Some(asked_for) = refused(&cmd) {
        return bad_arg_output(
            format!(
                "watch repeats read-only commands only (read, scan, vcc, spist, i2c or spi with --rx and no --tx), not {asked_for}"
            ),
            json_requested || cli.json,
        );
    }
    // A `--serial` on the line wins over the session's.
    let ctx = Ctx {
        serial: cli.serial.or_else(|| ctx.serial.clone()),
        ..ctx.clone()
    };
    let color = colored::control::SHOULD_COLORIZE.should_colorize();
    let json = ctx.json || cli.json;
    // The latest sample is rewritten in place on a terminal that takes
    // the color codes as well: both need the same escape sequences.
    let live = !json && color && std::io::stdout().is_terminal();
    let mark = color.then_some((CHANGED, RESET));
    let failure = color.then_some((FAILED, RESET));
    let mut announced = false;
    // Whether the latest sample stands on the line under the cursor.
    let mut drawn = false;

    let started = Instant::now();
    let (mut samples, mut changes, mut errors) = (0u64, 0u64, 0u64);
    let mut last: Option<Sample> = None;
    let mut interrupted = false;
    loop {
        if count.is_some_and(|n| samples >= n) {
            break;
        }
        if interrupt::received() {
            interrupted = true;
            break;
        }
        let time = journal::clock();
        let (result, captured) =
            ui::capture(|| journal::unlogged(|| run_command(cmd.clone(), &ctx)));
        samples += 1;
        // A usage error comes out the same every time: nothing to wait for.
        if result == Err(2) {
            if json {
                println!("{}", ui::document(&captured, false, 2));
            } else {
                for hint in &captured.hints {
                    ui::hint(hint);
                }
                for error in &captured.errors {
                    ui::error(error);
                }
            }
            return Err(2);
        }
        // Said with the first sample, not before it: a line that was wrong
        // from the start has its error for an answer.
        if !announced {
            announced = true;
            if !json {
                ui::stderr_line(&format!("every {}; Ctrl+C stops", spelled(interval)));
            }
        }
        let sample = Sample::new(&captured, result.err());
        let changed = last
            .as_ref()
            .is_none_or(|previous| !sample.same_as(previous));
        #[cfg(debug_assertions)]
        eprintln!(
            "[debug] watch::run: sample {samples} exit={:?} changed={changed} errors={errors}",
            result.err()
        );
        if let Sample::Failed(text) = &sample {
            errors += 1;
            if changed {
                // The same error over and over is said once.
                crate::journal::error(text);
            }
        } else if changed && last.is_some() {
            changes += 1;
        }
        if changed {
            if json {
                let mut document =
                    ui::document(&captured, result.is_ok(), result.err().unwrap_or(0));
                document["time"] = json!(time);
                println!("{document}");
            } else {
                if drawn {
                    clear_line();
                    drawn = false;
                }
                let shown = match &sample {
                    Sample::Failed(_) => render(&sample, None, failure),
                    Sample::Fields(_) => {
                        crate::journal::result(&render(&sample, None, None));
                        render(&sample, last.as_ref(), mark)
                    }
                };
                println!("{time}  {shown}");
            }
        }
        last = Some(sample);
        if live {
            let text = live_line(
                &time,
                &render(last.as_ref().unwrap(), None, None),
                samples,
                changes,
                errors,
            );
            print!("\r{CLEAR_LINE}{text}");
            let _ = std::io::stdout().flush();
            drawn = true;
        }
        // Not after the last sample of a counted run.
        if count.is_none_or(|n| samples < n) {
            interrupt::pause(interval);
        }
    }
    if drawn {
        clear_line();
    }
    let duration = started.elapsed().as_secs_f64();
    // An error seen is the command's failure, as after one run.
    let exit = if interrupted {
        interrupt::EXIT_CODE
    } else if errors > 0 {
        1
    } else {
        0
    };
    let ok = exit == 0;
    if json {
        let mut document = ui::status_document(ok, exit);
        if !ok {
            document["error"]["messages"] = json!([if interrupted {
                "watch interrupted"
            } else {
                "one or more samples failed"
            }]);
        }
        document["samples"] = json!(samples);
        document["changes"] = json!(changes);
        document["errors"] = json!(errors);
        document["duration_s"] = json!((duration * 10.0).round() / 10.0);
        println!("{document}");
    } else {
        ui::result(&[
            ("samples", samples.to_string()),
            ("changes", changes.to_string()),
            ("errors", errors.to_string()),
            ("duration", format!("{duration:.1}s")),
        ]);
    }
    match exit {
        0 => Ok(()),
        code => Err(code),
    }
}

fn clear_line() {
    print!("\r{CLEAR_LINE}");
    let _ = std::io::stdout().flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn the_options_are_found_wherever_they_are_typed() {
        let (interval, count, command) =
            options(&["read", "0x20", "4", "--interval", "200ms", "--count", "5"]).unwrap();
        assert_eq!((interval, count), (Some(ms(200)), Some(5)));
        assert_eq!(command, ["read", "0x20", "4"]);
        let (interval, count, command) = options(&["--interval=1.5s", "--count=1", "vcc"]).unwrap();
        assert_eq!((interval, count), (Some(ms(1500)), Some(1)));
        assert_eq!(command, ["vcc"]);
        let (interval, count, command) = options(&["spist", "--interval", "1s"]).unwrap();
        assert_eq!((interval, count), (Some(ms(1000)), None));
        assert_eq!(command, ["spist"]);
        // Nothing of theirs is left in the command.
        assert_eq!(
            options(&["scan", "--serial", "SI1"]).unwrap(),
            (None, None, vec!["scan", "--serial", "SI1"])
        );
        for (tail, said) in [
            (vec!["scan", "--count"], "needs a value"),
            (vec!["scan", "--interval", "--count", "3"], "needs a value"),
            (
                vec!["scan", "--interval", "5"],
                "--interval 5: a duration needs a unit",
            ),
            (vec!["scan", "--count", "0"], "at least 1"),
            (vec!["scan", "--count", "x"], "at least 1"),
        ] {
            assert!(options(&tail).unwrap_err().contains(said), "{tail:?}");
        }
    }

    #[test]
    fn only_what_reads_is_repeated() {
        let command = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once("si104").chain(args.iter().copied()))
                .unwrap()
                .command
                .unwrap()
        };
        let may = |args: &[&str]| assert_eq!(refused(&command(args)), None, "{args:?}");
        let may_not = |args: &[&str], said: &str| {
            assert_eq!(refused(&command(args)), Some(said), "{args:?}");
        };
        may(&["read", "0x20", "4"]);
        may(&["scan"]);
        may(&["vcc"]);
        may(&["spist"]);
        may(&["i2c", "--addr", "0x45", "--rx", "2"]);
        may(&["spi", "--rx", "2"]);
        may_not(
            &["slave", "read", "4"],
            "slave read, write, push, pop or configure",
        );
        may_not(
            &["slave", "pop", "2"],
            "slave read, write, push, pop or configure",
        );
        may_not(&["write", "0x20", "aa"], "that command");
        // A pointer of one byte is still a write, each sample.
        may_not(
            &["i2c", "--addr", "0x45", "--tx", "20", "--rx", "2"],
            "i2c with --tx",
        );
        may_not(&["i2c", "--addr", "0x45", "--tx", "aa"], "i2c with --tx");
        may_not(&["spi", "--tx", "aa", "--rx", "2"], "spi with --tx");
        may_not(&["i2c", "--addr", "0x45"], "i2c without --rx");
        may_not(&["spi"], "spi without --rx");
        may_not(&["vcc", "--on"], "vcc with --on or --off");
        may_not(&["vcc", "--off"], "vcc with --on or --off");
        may_not(
            &["slave", "write", "aa"],
            "slave read, write, push, pop or configure",
        );
        may_not(
            &["slave", "configure", "0x42"],
            "slave read, write, push, pop or configure",
        );
        may_not(&["raw", "4", "0x1E"], "that command");
    }

    fn fields(pairs: &[(&str, &str)]) -> Sample {
        Sample::Fields(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
                .collect(),
        )
    }

    #[test]
    fn a_change_is_what_the_compare_sees() {
        let first = fields(&[("data_hex", "11223344"), ("size", "4")]);
        assert!(first.same_as(&fields(&[("data_hex", "11223344"), ("size", "4")])));
        assert!(!first.same_as(&fields(&[("data_hex", "1122aa44"), ("size", "4")])));
        // The length is part of the data.
        assert!(!first.same_as(&fields(&[("data_hex", "112233"), ("size", "3")])));
        // The ADC reading and the counters move by themselves.
        let rail = fields(&[
            ("output", "yes"),
            ("measured", "3218 mV"),
            ("transactions", "12 (3 errors)"),
        ]);
        let later = fields(&[
            ("output", "yes"),
            ("measured", "3100 mV"),
            ("transactions", "99 (3 errors)"),
        ]);
        assert!(rail.same_as(&later));
        assert!(!rail.same_as(&fields(&[
            ("output", "no"),
            ("measured", "3218 mV"),
            ("transactions", "12 (3 errors)")
        ])));
        assert!(!Sample::Failed("no adapter".into()).same_as(&rail));
        assert!(!Sample::Failed("no adapter".into()).same_as(&Sample::Failed("busy".into())));
    }

    #[test]
    fn what_changed_is_marked_and_only_that() {
        let was = fields(&[("data_hex", "11223344"), ("size", "4")]);
        let now = fields(&[("data_hex", "1122aa44"), ("size", "4")]);
        assert_eq!(render(&now, Some(&was), None), "data_hex=1122aa44  size=4");
        // The changed byte alone, between the marks.
        assert_eq!(
            render(&now, Some(&was), Some(("<", ">"))),
            "data_hex=1122<aa>44  size=4"
        );
        // Any other changed value whole.
        let other = fields(&[("data_hex", "11223344"), ("size", "5")]);
        assert_eq!(
            render(&other, Some(&was), Some(("<", ">"))),
            "data_hex=11223344  size=<5>"
        );
        // Changed bytes next to each other are marked together.
        let neighbors = fields(&[("data_hex", "aaaabb44"), ("size", "4")]);
        assert_eq!(
            render(&neighbors, Some(&was), Some(("<", ">"))),
            "data_hex=<aaaabb>44  size=4"
        );
        // A value that emptied has nothing to put the marks around.
        let emptied = fields(&[("data_hex", ""), ("size", "0")]);
        assert_eq!(
            render(&emptied, Some(&was), Some(("<", ">"))),
            "data_hex=  size=<0>"
        );
        // A length change is marked whole, and a list too.
        let shorter = fields(&[("data_hex", "1122"), ("size", "2")]);
        assert_eq!(
            render(&shorter, Some(&was), Some(("<", ">"))),
            "data_hex=<1122>  size=<2>"
        );
        let now = Sample::Fields(vec![("addresses".into(), json!(["0x42", "0x50"]))]);
        let was = Sample::Fields(vec![("addresses".into(), json!(["0x42"]))]);
        assert_eq!(
            render(&now, Some(&was), Some(("<", ">"))),
            "addresses=<0x42 0x50>"
        );
        // Nothing is marked against nothing, or against an error.
        assert_eq!(
            render(&shorter, None, Some(("<", ">"))),
            "data_hex=1122  size=2"
        );
        assert_eq!(
            render(
                &shorter,
                Some(&Sample::Failed("x".into())),
                Some(("<", ">"))
            ),
            "data_hex=1122  size=2"
        );
        assert_eq!(
            render(
                &Sample::Failed("nobody there".into()),
                Some(&was),
                Some(("<", ">"))
            ),
            "<error: nobody there>"
        );
    }

    #[test]
    fn the_live_line_fits_and_counts_in_what_it_cuts() {
        let short = live_line("23:48:44.016", "data_hex=11223344  size=4", 42, 1, 0);
        assert_eq!(
            short,
            "23:48:44.016  data_hex=11223344  size=4  samples=42 changes=1 errors=0"
        );
        assert_eq!(short.chars().count(), 70);
        let long = live_line("23:48:44.016", &"ab".repeat(200), 42, 1, 0);
        assert!(
            long.ends_with("...  samples=42 changes=1 errors=0"),
            "{long}"
        );
        assert!(long.starts_with("23:48:44.016  abab"), "{long}");
        assert!(
            long.chars().count() <= LIVE_WIDTH,
            "{}",
            long.chars().count()
        );
        assert_eq!(spelled(ms(500)), "500ms");
        assert_eq!(spelled(ms(2000)), "2s");
        assert_eq!(spelled(ms(1500)), "1500ms");
    }

    #[test]
    fn the_tail_is_the_command_and_the_options_are_validated_twice_over() {
        let watch = |args: &[&str]| match Cli::try_parse_from(
            std::iter::once("si104").chain(args.iter().copied()),
        )
        .unwrap()
        .command
        {
            Some(Commands::Watch {
                interval,
                count,
                rest,
            }) => (interval, count, rest),
            _ => panic!("not a watch"),
        };
        let (interval, count, rest) = watch(&["watch", "read", "0x20", "4", "--interval", "200ms"]);
        assert_eq!((interval, count), (None, None));
        assert_eq!(rest, ["read", "0x20", "4", "--interval", "200ms"]);
        // Before the command they are clap's to check.
        let (interval, count, rest) =
            watch(&["watch", "--interval", "1.5s", "--count", "3", "vcc"]);
        assert_eq!((interval, count), (Some(ms(1500)), Some(3)));
        assert_eq!(rest, ["vcc"]);
        assert!(Cli::try_parse_from(["si104", "watch", "--interval", "5", "vcc"]).is_err());
        assert!(Cli::try_parse_from(["si104", "watch"]).is_err());
        // Register positionals are parsed directly by the shared CLI.
        let read = Cli::try_parse_from(std::iter::once("si104").chain(["read", "0x20", "4"]))
            .unwrap()
            .command;
        assert!(matches!(read, Some(Commands::ReadRegs { ref reg, size: 4, .. }) if reg == "0x20"));
    }
}
