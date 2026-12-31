//! Progress line shown during a scan.

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::format::{SizeFormat, escape_name, format_number, format_size};
use crate::scan::Progress;
use crate::tree::Dir;

/// Runs a scan, showing progress on stderr unless it is suppressed.
pub fn with_progress(
    hidden: bool,
    scan: impl FnOnce(&Progress) -> io::Result<Dir>,
) -> io::Result<Dir> {
    if hidden || !io::stderr().is_terminal() {
        return scan(&Progress::default());
    }
    let progress = Progress::new(true);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reporter = scope.spawn(|| report_progress(&progress, &done));
        let result = scan(&progress);
        done.store(true, Ordering::Relaxed);
        // A quick scan must not wait for the next refresh.
        reporter.thread().unpark();
        result
    })
}

/// Draws progress until the scan finishes.
fn report_progress(progress: &Progress, done: &AtomicBool) {
    const SPINNER: [char; 4] = ['|', '/', '-', '\\'];
    let mut frame = 0usize;
    let mut stderr = io::stderr().lock();

    while !done.load(Ordering::Relaxed) {
        std::thread::park_timeout(Duration::from_millis(100));
        if done.load(Ordering::Relaxed) {
            break;
        }

        let current = progress.current_dir();
        let _ = write!(
            stderr,
            // Without wrapping, a narrow terminal still shows a single line.
            "\r\u{1b}[K\u{1b}[?7l {} {} items, {} — {}\u{1b}[?7h",
            SPINNER[frame % SPINNER.len()],
            format_number(progress.items()),
            format_size(progress.usage(), SizeFormat::Binary),
            elide(&escape_name(&current.to_string_lossy()), 60),
        );
        let _ = stderr.flush();
        frame += 1;
    }

    let _ = write!(stderr, "\r\u{1b}[K");
    let _ = stderr.flush();
}

/// Trims a path from the left to fit the progress line.
fn elide(text: &str, width: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= width {
        return text.to_string();
    }
    format!(
        "...{}",
        chars[chars.len() - width + 3..].iter().collect::<String>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_paths_are_escaped_before_elision() {
        let shown = elide(&escape_name("/tmp/a\n\u{1b}\u{202e}"), 60);
        assert_eq!(shown, r"/tmp/a\n\x1b\u{202e}");
    }
}
