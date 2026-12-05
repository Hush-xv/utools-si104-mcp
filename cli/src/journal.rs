//! Operation log: what was typed and what came back. One file per session
//! typed at a terminal: a header, then one line per command with its
//! outcome, duration and the script-readable result lines (`data_hex=...`,
//! `found=...`). The interactive shell logs by default; a one-shot command
//! logs with `--log` or `--log-file`. A shell fed from a pipe and the
//! one-shot `--log` runs share one file per day, so that scripts cannot
//! push the typed sessions out of the kept files.
//!
//! ```text
//! # si104 1.0.0  start 2026-12-03T19:41:14.250+08:00  serial=auto  config=(none)  profile=(none)
//! 2026-12-03 19:41:20.102  ok  0.61s  scan --ch 0 --rate 100k  found=1 addresses=0x45
//! 2026-12-03 19:41:25.480  ok  0.02s  read 0x20 4  (iic 0, addr 0x45, 100 kHz)  data_hex=11223344 size=4
//! 2026-12-03 19:41:35.010  exit 1  0.03s  scan --ch 2  error: channel 2 is configured as an I2C slave
//! ```
//!
//! Logging must never get in the way of a command: a log that cannot be
//! opened is reported once and then skipped. Each line is written straight
//! to the file, because closing the console window ends the process without
//! running any cleanup.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use time::format_description::{self, BorrowedFormatItem};
use time::OffsetDateTime;

/// Log files kept in the default folder, as probe-rs keeps 20.
const MAX_LOG_FILES: usize = 20;

/// The exit code of a command that reported an error without setting one:
/// a usage error, which clap and `bad_arg` exit with too.
const USAGE_ERROR: i32 = 2;

/// The command being logged, from `begin` to `finish`.
pub(crate) struct Current {
    line: String,
    started: Option<Instant>,
    /// What unqualified commands act on (the shell's session).
    context: Option<String>,
    results: Vec<String>,
    /// The blocks shown under the command, with one field per line.
    blocks: Vec<String>,
    errors: Vec<String>,
    /// The exit code, when the command failed; `USAGE_ERROR` for an error
    /// that set none.
    exit: Option<i32>,
}

impl Current {
    const fn new() -> Self {
        Self {
            line: String::new(),
            started: None,
            context: None,
            results: Vec::new(),
            blocks: Vec::new(),
            errors: Vec::new(),
            exit: None,
        }
    }
}

struct Journal {
    path: Option<PathBuf>,
    file: Option<File>,
    /// Recording paused from the shell (`log off`); the file stays open.
    paused: bool,
    /// A sample of `watch` is running: it adds nothing to the line being
    /// logged. Not the user's pause: a line refused meanwhile still ends
    /// with its exit code, which its errors give it.
    quiet: bool,
    current: Current,
}

static JOURNAL: Mutex<Journal> = Mutex::new(Journal {
    path: None,
    file: None,
    paused: false,
    quiet: false,
    current: Current::new(),
});

/// Run `f` on the journal. A poisoned lock still holds usable data.
fn with_journal<T>(f: impl FnOnce(&mut Journal) -> T) -> T {
    let mut journal = JOURNAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut journal)
}

/// Now, in local time; UTC where the offset cannot be had. The first call
/// fixes that decision for the process, so `start` makes it early.
fn now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

/// `2026-12-03 19:41:25.480`. The date is on every line: a session can run
/// over midnight, and `--log-file` is appended to for days.
fn clock_format() -> &'static [BorrowedFormatItem<'static>] {
    static FORMAT: OnceLock<Vec<BorrowedFormatItem<'static>>> = OnceLock::new();
    FORMAT.get_or_init(|| {
        format_description::parse_borrowed::<1>(
            "[year]-[month]-[day] [hour]:[minute]:[second].[subsecond digits:3]",
        )
        .expect("a valid time format")
    })
}

/// `20261204`, for the one file a day has.
fn day_format() -> &'static [BorrowedFormatItem<'static>] {
    static FORMAT: OnceLock<Vec<BorrowedFormatItem<'static>>> = OnceLock::new();
    FORMAT.get_or_init(|| {
        format_description::parse_borrowed::<1>("[year][month][day]").expect("a valid time format")
    })
}

/// `19:41:25.480`, the time of day on a line of `watch`.
pub fn clock() -> String {
    static FORMAT: OnceLock<Vec<BorrowedFormatItem<'static>>> = OnceLock::new();
    let format = FORMAT.get_or_init(|| {
        format_description::parse_borrowed::<1>("[hour]:[minute]:[second].[subsecond digits:3]")
            .expect("a valid time format")
    });
    now().format(format).unwrap_or_default()
}

/// `20261203-194125`, for file names: they sort by time.
fn stamp_format() -> &'static [BorrowedFormatItem<'static>] {
    static FORMAT: OnceLock<Vec<BorrowedFormatItem<'static>>> = OnceLock::new();
    FORMAT.get_or_init(|| {
        format_description::parse_borrowed::<1>("[year][month][day]-[hour][minute][second]")
            .expect("a valid time format")
    })
}

/// Start logging to `path`, appending, and write the header: the tool
/// version, the start time and the session `settings`.
pub fn start(path: &Path, settings: &[(&str, String)]) {
    // Called before the journal is touched: see `now`.
    let started = now();
    let started = started
        .replace_nanosecond(u32::from(started.millisecond()) * 1_000_000)
        .unwrap_or(started);
    let started = started
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();
    let mut header = vec![
        format!("si104 {}", env!("CARGO_PKG_VERSION")),
        format!("start {started}"),
    ];
    header.extend(settings.iter().map(|(key, value)| format!("{key}={value}")));
    let header = format!("# {}\n", header.join("  "));

    with_journal(|journal| {
        journal.file = None;
        journal.path = None;
        journal.paused = false;
        journal.current = Current::new();
        let file = OpenOptions::new().create(true).append(true).open(path);
        match file {
            Ok(mut file) => {
                // No `ui::error` here: it logs, and the lock is held.
                if let Err(error) = file.write_all(header.as_bytes()) {
                    crate::ui::note(&format!(
                        "operation log is off: {}: {}",
                        path.display(),
                        crate::util::io_reason(&error)
                    ));
                    return;
                }
                journal.file = Some(file);
                journal.path = Some(path.to_path_buf());
            }
            Err(error) => crate::ui::note(&format!(
                "operation log is off: {}: {}",
                path.display(),
                crate::util::io_reason(&error)
            )),
        }
    });
}

/// How long a default log file lasts.
#[derive(Clone, Copy)]
pub enum Scope {
    /// One file per interactive session.
    Session,
    /// One file per day, shared by the one-shot runs that ask for `--log`
    /// and by the shells fed from a pipe: a script's many runs must not
    /// push the session logs out of the kept files.
    Day,
}

/// A file in the default folder, `%LOCALAPPDATA%\utools\si104\data\logs`
/// on Windows. It exists before the old files are pruned, so it counts as
/// one of the `MAX_LOG_FILES` kept and is never the one deleted.
pub fn default_path(scope: Scope) -> Result<PathBuf, String> {
    let directory = directories::ProjectDirs::from("rs", "utools", "si104")
        .ok_or_else(|| "the application data directory could not be determined".to_string())?
        .data_local_dir()
        .join("logs");
    fs::create_dir_all(&directory).map_err(|error| {
        format!(
            "{}: {}",
            directory.display(),
            crate::util::io_reason(&error)
        )
    })?;
    let path = match scope {
        Scope::Session => {
            let stamp = now()
                .format(stamp_format())
                .map_err(|error| error.to_string())?;
            create_session_file(&directory, &stamp)?
        }
        Scope::Day => {
            // `si104-20261204.log` sorts right before that day's sessions
            // (`si104-20261204_0000.log`), so pruning by name is by time.
            let day = now()
                .format(day_format())
                .map_err(|error| error.to_string())?;
            let path = directory.join(format!("si104-{day}.log"));
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|error| {
                    format!("{}: {}", path.display(), crate::util::io_reason(&error))
                })?;
            path
        }
    };
    prune(&directory);
    Ok(path)
}

/// Reserve a distinct name even when two shells start in the same second.
fn create_session_file(directory: &Path, stamp: &str) -> Result<PathBuf, String> {
    for sequence in 0..10_000 {
        let path = directory.join(format!("si104-{stamp}_{sequence:04}.log"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "{}: {}",
                    path.display(),
                    crate::util::io_reason(&error)
                ))
            }
        }
    }
    Err(format!(
        "{}: no free log file name for {stamp}",
        directory.display()
    ))
}

/// Delete the oldest session logs beyond `MAX_LOG_FILES`.
fn prune(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut logs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("si104-") && name.ends_with(".log"))
        })
        .collect();
    // The names start with the time stamp, so sorting by name is by time.
    logs.sort();
    for old in &logs[..logs.len().saturating_sub(MAX_LOG_FILES)] {
        let _ = fs::remove_file(old);
    }
}

/// The file being written, when logging is on.
pub fn path() -> Option<PathBuf> {
    with_journal(|journal| journal.path.clone())
}

/// Start logging the line that was typed. `context` names what unqualified
/// commands act on, when the shell has a session.
pub fn begin(line: &str, context: Option<String>) {
    with_journal(|journal| {
        let recording = journal.file.is_some() && !journal.paused;
        journal.current = Current {
            line: line.to_string(),
            started: recording.then(Instant::now),
            context,
            ..Current::new()
        }
    });
}

/// Run `f` adding nothing to the line being logged. `watch` samples a
/// command many times under one line, and says what it saw itself.
pub fn unlogged<T>(f: impl FnOnce() -> T) -> T {
    let was = with_journal(|journal| std::mem::replace(&mut journal.quiet, true));
    let value = f();
    with_journal(|journal| journal.quiet = was);
    value
}

/// A result line of the current command, as printed for scripts.
pub fn result(text: &str) {
    with_journal(|journal| {
        if !journal.quiet {
            journal.current.results.push(text.to_string());
        }
    });
}

/// A block the command showed, such as a channel's status: a heading and
/// one indented `Label=value` line per field.
pub fn block(title: Option<&str>, rows: &[(&str, String)]) {
    with_journal(|journal| {
        if journal.quiet || journal.current.started.is_none() {
            return;
        }
        let mut lines = Vec::with_capacity(rows.len() + title.is_some() as usize);
        if let Some(title) = title {
            lines.push(format!("{title}:"));
        }
        let field_indent = if title.is_some() { "  " } else { "" };
        lines.extend(
            rows.iter()
                .map(|(label, value)| format!("{field_indent}{label}={value}")),
        );
        journal.current.blocks.extend(lines);
        #[cfg(debug_assertions)]
        eprintln!(
            "[debug] journal::block: title={} fields={} result=queued",
            title.unwrap_or("(none)"),
            rows.len()
        );
    });
}

/// Stop writing lines, from the shell's `log off`.
pub fn pause() {
    with_journal(|journal| journal.paused = true);
}

/// Write again, from the shell's `log on`.
pub fn resume() {
    with_journal(|journal| journal.paused = false);
}

/// Whether `log off` paused recording.
pub fn paused() -> bool {
    with_journal(|journal| journal.paused)
}

/// An error reported for the current command.
pub fn error(text: &str) {
    with_journal(|journal| {
        if !journal.quiet {
            journal.current.errors.push(text.to_string());
        }
    });
}

/// The exit code of the current command, which failed.
pub fn exit(code: i32) {
    with_journal(|journal| journal.current.exit = Some(code));
}

/// Write the line of the command begun with `begin`, and under it the
/// blocks it showed. Returns the exit code when the command failed: the one
/// reported with `exit`, or `USAGE_ERROR` for an error that reported none,
/// so that a refused line ends like every other failed one.
pub fn finish() -> Option<i32> {
    with_journal(|journal| {
        if journal.current.exit.is_none() && !journal.current.errors.is_empty() {
            journal.current.exit = Some(USAGE_ERROR);
        }
        let code = journal.current.exit;
        if let (Some(file), Some(started)) = (&mut journal.file, journal.current.started) {
            let time = now().format(clock_format()).unwrap_or_default();
            let mut lines = record(&time, started, &journal.current);
            lines.extend(
                journal
                    .current
                    .blocks
                    .iter()
                    .map(|block| format!("    {block}")),
            );
            let text = lines.join("\n");
            if file
                .write_all(text.as_bytes())
                .and_then(|()| file.write_all(b"\n"))
                .is_err()
            {
                // The disk went away: stop quietly.
                journal.file = None;
            }
        }
        journal.current = Current::new();
        code
    })
}

/// A line that is not a command, such as the adapters found at startup.
pub fn note(text: &str) {
    with_journal(|journal| {
        if journal.paused {
            return;
        }
        let Some(file) = &mut journal.file else {
            return;
        };
        let time = now().format(clock_format()).unwrap_or_default();
        let _ = writeln!(file, "{time}  {text}");
    });
}

/// Set the line being logged aside while the lines of a `source`d file are
/// logged each on their own; `restore` puts it back, in time for its own
/// outcome.
pub fn suspend() -> Current {
    with_journal(|journal| std::mem::replace(&mut journal.current, Current::new()))
}

pub fn restore(set_aside: Current) {
    with_journal(|journal| journal.current = set_aside);
}

/// The command line and any result continuations.
fn record(time: &str, started: Instant, current: &Current) -> Vec<String> {
    // shortcut: only `info` and profile listings have multi-line summaries;
    // extend if another command adds one.
    let separate_results = current.results.len() > 1
        && matches!(
            current.line.split_whitespace().next(),
            Some("info" | "profile")
        );
    #[cfg(debug_assertions)]
    eprintln!(
        "[debug] journal::record: command={} results={} separate={} result=start",
        current.line,
        current.results.len(),
        separate_results
    );
    let status = match current.exit {
        Some(code) => format!("exit {code}"),
        None => "ok".to_string(),
    };
    let mut parts = vec![
        time.to_string(),
        status,
        format!("{:.2}s", started.elapsed().as_secs_f32()),
        current.line.clone(),
    ];
    if let Some(context) = &current.context {
        parts.push(format!("({context})"));
    }
    if !separate_results {
        parts.extend(current.results.iter().cloned());
    }
    parts.extend(current.errors.iter().map(|error| format!("error: {error}")));
    let mut lines = vec![parts.join("  ")];
    if separate_results {
        lines.extend(current.results.iter().map(|result| format!("    {result}")));
    }
    #[cfg(debug_assertions)]
    eprintln!("[debug] journal::record: lines={} result=ok", lines.len());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current(exit: Option<i32>, results: &[&str], errors: &[&str]) -> Current {
        Current {
            line: "read 0x20 4".to_string(),
            started: Some(Instant::now()),
            context: Some("iic 0, addr 0x45, 100 kHz".to_string()),
            results: results.iter().map(|text| text.to_string()).collect(),
            blocks: Vec::new(),
            errors: errors.iter().map(|text| text.to_string()).collect(),
            exit,
        }
    }

    /// The journal is one for the process: tests that write a log line
    /// take turns.
    fn turn() -> std::sync::MutexGuard<'static, ()> {
        crate::JOURNAL_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn a_command_takes_its_blocks_and_a_pause_stops_the_writing() {
        let _turn = turn();
        let path = std::env::temp_dir().join(format!("si104-journal-{}.log", std::process::id()));
        let _ = fs::remove_file(&path);
        start(&path, &[("serial", "auto".to_string())]);
        begin("vcc", None);
        block(
            Some("VCC"),
            &[
                ("Output", "yes".to_string()),
                ("Measured", "3094 mV".to_string()),
            ],
        );
        finish();
        pause();
        begin("scan", None);
        finish();
        resume();
        begin("bogus", None);
        error("nope");
        // An error that set no exit code ends as a usage error.
        assert_eq!(finish(), Some(USAGE_ERROR));
        // Leave no file open for the other tests (the note this prints is
        // expected).
        start(Path::new("/no-such-dir/si104.log"), &[]);

        let text = fs::read_to_string(&path).unwrap();
        let _ = fs::remove_file(&path);
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].starts_with("# si104 ") && lines[0].contains("serial=auto"),
            "{}",
            lines[0]
        );
        // Another test may report an error into this record meanwhile, so
        // only check what must be on the line.
        assert!(lines[1].contains("  vcc"), "{}", lines[1]);
        assert_eq!(lines[2], "    VCC:");
        assert_eq!(lines[3], "      Output=yes");
        assert_eq!(lines[4], "      Measured=3094 mV");
        assert!(
            lines.iter().all(|line| !line.contains("  scan")),
            "a paused command leaves no line: {text}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("  exit 2  ") && line.contains("error: nope")),
            "{text}"
        );
    }

    #[test]
    fn a_sourced_file_logs_its_lines_under_its_own_line() {
        let _turn = turn();
        let path = std::env::temp_dir().join(format!("si104-source-{}.log", std::process::id()));
        let _ = fs::remove_file(&path);
        start(&path, &[]);
        begin(
            "source half.si104",
            Some("iic 0, addr -, 100 kHz".to_string()),
        );
        let own_line = suspend();
        begin("rate 9k", Some("iic 0, addr -, 100 kHz".to_string()));
        error("rate must be 10k..1m");
        assert_eq!(finish(), Some(USAGE_ERROR));
        restore(own_line);
        exit(USAGE_ERROR);
        assert_eq!(finish(), Some(USAGE_ERROR));
        start(Path::new("/no-such-dir/si104.log"), &[]);

        let text = fs::read_to_string(&path).unwrap();
        let _ = fs::remove_file(&path);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        // The line of the file comes first; the `source` closes over it.
        assert!(
            lines[1].contains("  rate 9k  (iic 0, addr -, 100 kHz)  error: rate must"),
            "{}",
            lines[1]
        );
        assert!(
            lines[2].contains("  exit 2  ") && lines[2].contains("  source half.si104  "),
            "{}",
            lines[2]
        );
    }

    #[test]
    fn an_unlogged_run_adds_nothing_to_the_line() {
        let _turn = turn();
        let path = std::env::temp_dir().join(format!("si104-unlogged-{}.log", std::process::id()));
        let _ = fs::remove_file(&path);
        start(&path, &[]);
        begin("watch read 0x20 4", None);
        result("changes=1");
        unlogged(|| {
            result("data_hex=11223344 size=4");
            error("no slave at 0x20");
        });
        result("samples=5");
        assert_eq!(finish(), None, "a sample's error failed the line");
        start(Path::new("/no-such-dir/si104.log"), &[]);

        let text = fs::read_to_string(&path).unwrap();
        let _ = fs::remove_file(&path);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(
            lines[1].contains("changes=1  samples=5"),
            "the samples' own lines are missing: {text}"
        );
        assert!(
            !lines[1].contains("data_hex") && !lines[1].contains("error:"),
            "a sample reached the line: {text}"
        );
    }

    #[test]
    fn a_line_holds_outcome_duration_command_results_then_errors() {
        let line = record(
            "19:41:25.480",
            Instant::now(),
            &current(None, &["data_hex=11223344 size=4"], &[]),
        )
        .remove(0);
        let fields: Vec<&str> = line.split("  ").collect();
        assert_eq!(
            fields[..5],
            [
                "19:41:25.480",
                "ok",
                fields[2],
                "read 0x20 4",
                "(iic 0, addr 0x45, 100 kHz)",
            ]
        );
        assert!(fields[2].ends_with("s"), "{}", fields[2]);
        assert_eq!(fields[5], "data_hex=11223344 size=4");

        // An error that set no exit code is a usage error, and the exit
        // code leads while the error text still ends the line.
        let line = record(
            "00:00:00.000",
            Instant::now(),
            &current(Some(USAGE_ERROR), &[], &["no addr yet"]),
        )
        .remove(0);
        assert!(line.starts_with("00:00:00.000  exit 2  "), "{line}");
        assert!(line.ends_with("  error: no addr yet"), "{line}");

        // The exit code wins over the error text.
        let line = record(
            "00:00:00.000",
            Instant::now(),
            &current(Some(1), &["found=0"], &["bus timeout"]),
        )
        .remove(0);
        assert!(line.contains("  exit 1  "), "{line}");
        assert!(line.ends_with("found=0  error: bus timeout"), "{line}");
    }

    #[test]
    fn multi_line_summaries_are_written_as_indented_continuations() {
        for command in ["info", "profile"] {
            let mut current = current(None, &["Detected adapter: SI104", "iic 0 master"], &[]);
            current.line = command.to_string();
            let lines = record("19:41:25.480", Instant::now(), &current);
            let expected_tail = format!("{command}  (iic 0, addr 0x45, 100 kHz)");
            assert_eq!(lines.len(), 3);
            assert!(lines[0].ends_with(expected_tail.as_str()));
            assert_eq!(lines[1], "    Detected adapter: SI104");
            assert_eq!(lines[2], "    iic 0 master");
        }
    }

    #[test]
    fn only_the_newest_session_logs_are_kept() {
        let directory = std::env::temp_dir().join(format!("si104-logs-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        for second in 0..23 {
            File::create(directory.join(format!("si104-20261203-0000{second:02}.log"))).unwrap();
        }
        File::create(directory.join("other.log")).unwrap();
        prune(&directory);
        let mut left: Vec<String> = fs::read_dir(&directory)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left.len(), 21, "{left:?}");
        assert_eq!(left[0], "other.log");
        assert_eq!(
            left[1], "si104-20261203-000003.log",
            "the oldest three are gone"
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn sessions_started_in_the_same_second_keep_both_logs() {
        let directory =
            std::env::temp_dir().join(format!("si104-log-collision-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let first = create_session_file(&directory, "20261204-120000").unwrap();
        fs::write(&first, "first session").unwrap();
        let second = create_session_file(&directory, "20261204-120000").unwrap();
        assert_ne!(first, second);
        assert!(
            "si104-20261204-120000.log" < first.file_name().unwrap().to_str().unwrap(),
            "a new log must sort after an older same-second name"
        );
        assert_eq!(fs::read_to_string(&first).unwrap(), "first session");
        assert!(second.exists());
        let _ = fs::remove_dir_all(&directory);
    }
}
