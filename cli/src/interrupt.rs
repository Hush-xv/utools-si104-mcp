//! Ctrl+C as a flag. Where a line can run long (the shell, `watch`), the
//! signal is caught and the line that is running stops with `EXIT_CODE`,
//! instead of the process ending. At the prompt rustyline reads Ctrl+C as
//! a key of its own; no signal is made there.

use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static RECEIVED: AtomicBool = AtomicBool::new(false);

/// Exit code of a line Ctrl+C stopped, as a shell reports.
pub const EXIT_CODE: i32 = 130;

/// Catch Ctrl+C from here on. Without a handler the signal ends the
/// process, as it does for a one-shot command.
pub fn install() {
    if let Err(error) = ctrlc::set_handler(|| RECEIVED.store(true, Ordering::Relaxed)) {
        crate::ui::note(&format!("Ctrl+C will end the shell: {error}"));
    }
}

/// Whether Ctrl+C came since it was last acknowledged.
pub fn received() -> bool {
    RECEIVED.load(Ordering::Relaxed)
}

/// Set the flag the way the Ctrl+C handler does, for a test.
#[cfg(test)]
pub(crate) fn raise() {
    RECEIVED.store(true, Ordering::Relaxed);
}

/// Answer the Ctrl+C that stopped a line, as the prompt answers a
/// cancelled one. A terminal has echoed `^C` itself and needs only the
/// line break; a pipe or a file gets the marker.
pub fn acknowledge() {
    if RECEIVED.swap(false, Ordering::Relaxed) {
        #[cfg(debug_assertions)]
        eprintln!("[debug] interrupt::acknowledge: Ctrl+C stopped the last line");
        if std::io::stderr().is_terminal() {
            eprintln!();
        } else {
            eprintln!("^C");
        }
    }
}

/// Wait `duration`, ending early when Ctrl+C comes. Whether it did. The
/// wait is cut into short slices so the flag is seen on every platform:
/// a Windows console delivers Ctrl+C on a thread of its own, and a
/// sleeping thread there is not woken by it.
pub fn pause(duration: Duration) -> bool {
    let until = Instant::now() + duration;
    while !received() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_lasts_its_duration_and_a_ctrl_c_ends_it() {
        // The flag is one for the process: the script tests take the same
        // turn, so none of them sees this test's Ctrl+C.
        let _turn = crate::JOURNAL_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(!received(), "a test left Ctrl+C pending");
        let started = Instant::now();
        assert!(!pause(Duration::from_millis(45)));
        assert!(started.elapsed() >= Duration::from_millis(45));
        // Acknowledging nothing prints nothing and changes nothing.
        acknowledge();
        assert!(!received());

        raise();
        let started = Instant::now();
        assert!(pause(Duration::from_secs(30)), "the pause ran on");
        assert!(started.elapsed() < Duration::from_secs(5));
        acknowledge();
        assert!(!received(), "Ctrl+C stayed pending for the next line");
    }
}
