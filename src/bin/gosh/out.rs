//! Everything `gosh` prints outside the TUI goes through here.
//!
//! `println!` panics when the reader goes away (`gosh list | head -1`), and
//! passes names chosen by a server or a torrent's author to the terminal
//! unfiltered, escape codes included. These helpers do neither.

use serde::Serialize;
use std::borrow::Cow;
use std::fmt;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::cli::OutputFormat;

static QUIET: AtomicBool = AtomicBool::new(false);
static STDOUT_ERROR: Mutex<Option<io::Error>> = Mutex::new(None);

/// `--quiet`: hide progress, notices, warnings and confirmations. Errors and
/// data that was asked for (`list`, `status`, any JSON) are still printed.
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

pub fn is_quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

/// Characters that move the cursor, change colors, or reorder text.
fn is_unsafe(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Make text from outside safe to show on one line of a terminal.
pub fn clean(text: &str) -> Cow<'_, str> {
    if text.contains(is_unsafe) {
        Cow::Owned(text.replace(is_unsafe, "\u{fffd}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// Like [`clean`], for text whose own line breaks and tabs are intended.
fn clean_lines(text: &str) -> Cow<'_, str> {
    let hostile = |c: char| is_unsafe(c) && c != '\n' && c != '\t';
    if text.contains(hostile) {
        Cow::Owned(text.replace(hostile, "\u{fffd}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// Write to stdout. The first failure is remembered for [`finish`]; the
/// command itself carries on, so a transfer is not lost to a closed pipe.
pub fn write_stdout(bytes: &[u8]) {
    let mut error = STDOUT_ERROR.lock().unwrap_or_else(|e| e.into_inner());
    if error.is_none() {
        let mut stdout = io::stdout().lock();
        if let Err(e) = stdout.write_all(bytes).and_then(|()| stdout.flush()) {
            *error = Some(e);
        }
    }
}

/// The error that cut stdout short, if any. A reader that stopped early
/// (`| head`) got what it wanted, so a broken pipe is not one.
pub fn finish() -> Option<io::Error> {
    STDOUT_ERROR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .filter(|e| e.kind() != io::ErrorKind::BrokenPipe)
}

#[doc(hidden)]
pub fn stdout_line(args: fmt::Arguments) {
    write_stdout(format!("{}\n", clean_lines(&args.to_string())).as_bytes());
}

#[doc(hidden)]
pub fn stderr_line(args: fmt::Arguments) {
    // Nowhere to report a failure to write to stderr.
    let _ = writeln!(io::stderr(), "{}", clean_lines(&args.to_string()));
}

/// Requested data, on stdout.
macro_rules! outln {
    () => { $crate::out::stdout_line(format_args!("")) };
    ($($arg:tt)*) => { $crate::out::stdout_line(format_args!($($arg)*)) };
}

/// A confirmation of something done, on stdout; hidden by `--quiet`.
macro_rules! sayln {
    () => { sayln!("") };
    ($($arg:tt)*) => {
        if !$crate::out::is_quiet() { $crate::out::stdout_line(format_args!($($arg)*)) }
    };
}

/// A remark for the person at the terminal, on stderr; hidden by `--quiet`.
macro_rules! noteln {
    ($($arg:tt)*) => {
        if !$crate::out::is_quiet() { $crate::out::stderr_line(format_args!($($arg)*)) }
    };
}

/// Print a value as JSON, on one line unless `json-pretty` was asked for.
pub fn json(value: &impl Serialize, format: OutputFormat) -> anyhow::Result<()> {
    let mut text = if format == OutputFormat::JsonPretty {
        serde_json::to_string_pretty(value)?
    } else {
        serde_json::to_string(value)?
    };
    // serde_json escapes the ASCII control characters but passes DEL and
    // the C1 range through; escaped they mean the same and stay harmless.
    let raw = |c: char| c != '\n' && is_unsafe(c);
    if text.contains(raw) {
        text = text
            .chars()
            .map(|c| match raw(c) {
                true => format!("\\u{:04x}", c as u32),
                false => c.to_string(),
            })
            .collect();
    }
    text.push('\n');
    write_stdout(text.as_bytes());
    Ok(())
}

/// Ask a yes/no question on stderr, so that stdout stays parseable.
/// Anything but "y", including no input at all, means no.
pub fn confirm(question: &str) -> anyhow::Result<bool> {
    let _ = write!(io::stderr(), "{} [y/N] ", clean(question));
    let _ = io::stderr().flush();
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer)? == 0 {
        // Nobody pressed Enter, so the line of the question is still open.
        let _ = writeln!(io::stderr());
    }
    let yes = matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes");
    if !yes {
        crate::format::print_error("Not confirmed; nothing was changed (use -y to skip this)");
    }
    Ok(yes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untrusted_text_cannot_drive_the_terminal() {
        assert_eq!(clean("plain name.iso"), "plain name.iso");
        assert_eq!(clean("naïve 你好 🌍"), "naïve 你好 🌍");
        assert_eq!(clean("a\x1b[2Jb\r\nc"), "a\u{fffd}[2Jb\u{fffd}\u{fffd}c");
        // C1 CSI, DEL, and a right-to-left override that hides an extension
        assert_eq!(
            clean("\u{9b}31m\x7f\u{202e}gpj.exe"),
            "\u{fffd}31m\u{fffd}\u{fffd}gpj.exe"
        );
        assert_eq!(clean_lines("a\n\tb\x07"), "a\n\tb\u{fffd}");
    }
}
