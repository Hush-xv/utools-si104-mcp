//! Scripts: a file of shell lines, run by `si104 --script FILE` or by
//! `source FILE` in the shell. The first line that fails stops the file
//! and names it, so a half-done setup is never taken for a whole one.

use crate::interrupt;
use crate::ui;
use crate::{config::Config, shell, Ctx};
use std::cell::Cell;

/// The lines that run: not blank, not a `#` comment, with their numbers.
pub fn lines(text: &str) -> Vec<(usize, &str)> {
    // A UTF-8 file from Notepad opens with a byte-order mark.
    text.trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

thread_local! {
    /// A script is running: a `source` inside it is refused.
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Run the lines of `path` in the session. The exit code is the first
/// failing line's, `interrupt::EXIT_CODE` when Ctrl+C stopped it, 2 when
/// the file could not be read or a script tried to run it; 0 when every
/// line ran, or one of them said `exit`, which ends the file and not the
/// shell.
pub fn run(path: &str, ctx: &mut Ctx, config: &Config, json_errors: bool) -> i32 {
    // Asked before the file is read, so a nested `source` is refused the
    // same whether or not its file exists.
    if RUNNING.with(|running| running.replace(true)) {
        #[cfg(debug_assertions)]
        eprintln!("[debug] script::run: refused, a script is running: {path}");
        ui::report_error(
            "script",
            "a script cannot run another script: merge the two files, or run them one after the other",
            2,
            &[],
            json_errors,
        );
        return 2;
    }
    let text = std::fs::read(path)
        // The commands are ASCII; a comment may be in any encoding.
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let code = match text {
        Ok(text) => run_lines(&lines(&text), path, ctx, config),
        Err(error) => {
            ui::report_error(
                "script",
                &format!("cannot read {path}: {}", crate::util::io_reason(&error)),
                2,
                &[],
                json_errors,
            );
            2
        }
    };
    RUNNING.with(|running| running.set(false));
    code
}

/// The lines of one file in order, until one of them fails, is
/// interrupted, or says `exit`.
fn run_lines(lines: &[(usize, &str)], path: &str, ctx: &mut Ctx, config: &Config) -> i32 {
    for (number, line) in lines {
        let outcome = shell::execute(line, ctx, config);
        #[cfg(debug_assertions)]
        eprintln!(
            "[debug] script::run_lines: {path}:{number} `{line}` exit={:?} quit={}",
            outcome.code, outcome.quit
        );
        if let Some(code) = outcome.code {
            ui::stderr_line(&format!(
                "{path}:{number}: stopped at `{line}` (exit code {code})"
            ));
            return code;
        }
        if interrupt::received() {
            ui::stderr_line(&format!("{path}:{number}: interrupted at `{line}`"));
            return interrupt::EXIT_CODE;
        }
        if outcome.quit {
            return 0;
        }
    }
    0
}

/// `source FILE` in the shell. The lines of the file are logged each on
/// their own; the line of the `source` itself is set aside meanwhile and
/// closes over them with its total.
pub fn source(parts: &[&str], ctx: &mut Ctx, config: &Config) {
    let Some(path) = parts.get(1).filter(|_| parts.len() == 2) else {
        return ui::error("usage: source FILE");
    };
    let own_line = crate::journal::suspend();
    let code = run(path, ctx, config, false);
    crate::journal::restore(own_line);
    if code != 0 {
        crate::journal::exit(code);
    }
}

/// `sleep 200ms`, `sleep 1.5s`: wait, cut short by Ctrl+C.
pub fn sleep(parts: &[&str]) {
    let Some(token) = parts.get(1).filter(|_| parts.len() == 2) else {
        return ui::error("usage: sleep DURATION, e.g. `sleep 200ms` or `sleep 1s`");
    };
    match crate::util::parse_duration(token) {
        Ok(duration) => {
            if interrupt::pause(duration) {
                crate::journal::exit(interrupt::EXIT_CODE);
            }
        }
        Err(message) => ui::error(&message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config::parse("[i2c]\nchannel = 0\nmode = 0\n").unwrap()
    }

    /// A file of `text` in a folder of this test: the folder and the path
    /// as typed.
    fn file(name: &str, text: &str) -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("si104-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        (dir, path.display().to_string())
    }

    // The journal is one for the process: tests that log a line take turns.
    fn turn() -> std::sync::MutexGuard<'static, ()> {
        crate::JOURNAL_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn blank_lines_and_comments_do_not_run_and_numbers_stay() {
        let text = "\u{feff}# top\r\nch 2\r\n\r\n  # indented\n  rate 400k  \n";
        assert_eq!(lines(text), [(2, "ch 2"), (5, "rate 400k")]);
        assert_eq!(lines("a\n\nb"), [(1, "a"), (3, "b")]);
        assert_eq!(lines(""), []);
    }

    #[test]
    fn a_failing_line_stops_the_file_and_names_it() {
        let _turn = turn();
        let (dir, path) = file("half.si104", "rate 9k\nch 2\n");
        let mut ctx = Ctx::default();
        let code = run(&path, &mut ctx, &config(), false);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(code, 2);
        assert_eq!(ctx.channel, 0, "the line after the failing one did not run");
    }

    #[test]
    fn a_script_cannot_run_another() {
        let _turn = turn();
        let (dir, path) = file("loop.si104", "source loop.si104\nch 2\n");
        let mut ctx = Ctx::default();
        let code = run(&path, &mut ctx, &config(), false);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(code, 2);
        assert_eq!(ctx.channel, 0, "the nested source ended the file");
    }

    #[test]
    fn exit_ends_the_file_and_a_missing_file_is_a_usage_error() {
        let _turn = turn();
        let (dir, path) = file("leave.si104", "ch 2\nexit\nch 3\n");
        let mut ctx = Ctx::default();
        assert_eq!(run(&path, &mut ctx, &config(), false), 0);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(ctx.channel, 2, "`exit` ended the file before the next line");
        assert_eq!(run("no-such-file.si104", &mut ctx, &config(), false), 2);
    }

    #[test]
    fn ctrl_c_stops_the_file_after_the_line_that_ran() {
        let _turn = turn();
        let (dir, path) = file("stop.si104", "ch 2\nch 3\n");
        let mut ctx = Ctx::default();
        interrupt::raise();
        let code = run(&path, &mut ctx, &config(), false);
        interrupt::acknowledge();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(code, interrupt::EXIT_CODE);
        assert_eq!(ctx.channel, 2, "a line ran after the Ctrl+C");
    }

    #[test]
    fn sleep_needs_a_unit() {
        let _turn = turn();
        let mut ctx = Ctx::default();
        shell::execute("sleep 20ms", &mut ctx, &config());
        for line in ["sleep", "sleep 5", "sleep 1s 2s", "sleep 1x"] {
            let outcome = shell::execute(line, &mut ctx, &config());
            assert_eq!(outcome.code, Some(2), "{line}");
        }
    }
}
