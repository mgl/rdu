//! rdu — a very fast disk usage analyzer.

mod cli;
mod delete;
mod filter;
mod format;
mod output;
mod report;
mod scan;
mod session;
mod tree;
mod tui;
mod web;

use std::error::Error;
use std::fs::File;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::Parser;

use cli::Cli;
use format::{SizeFormat, escape_name, format_number, format_size};
use output::Printer;
use scan::Progress;
use session::{Rescan, Session};

/// The allocator of musl, used by the released binaries, serializes the workers.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

type Fallible = Result<(), Box<dyn Error>>;

/// Stack of the thread that owns the tree. Pages are only used when touched;
/// rendering, exporting and freeing a tree recurse once per directory level.
const TREE_STACK: usize = 256 << 20;

/// Open files needed at most: one per level of the deepest supported tree, plus
/// one per worker.
const OPEN_FILES: u64 = tree::MAX_DEPTH as u64 + 1024;

fn main() -> ExitCode {
    let cli = Cli::parse();
    raise_open_file_limit();
    std::thread::Builder::new()
        .stack_size(TREE_STACK)
        .spawn(move || report_outcome(&cli))
        .and_then(|thread| {
            thread
                .join()
                .map_err(|_| io::Error::other("the main thread panicked"))
        })
        .unwrap_or_else(|err| {
            eprintln!("rdu: {err}");
            ExitCode::FAILURE
        })
}

/// Raises the soft limit on open files, which is often only 1024.
///
/// The walk keeps a directory open until everything below it is read. Without
/// enough descriptors, deep directories would be reported as unreadable.
fn raise_open_file_limit() {
    use rustix::process::{Resource, getrlimit, setrlimit};

    let mut limit = getrlimit(Resource::Nofile);
    let wanted = limit.maximum.map_or(OPEN_FILES, |max| max.min(OPEN_FILES));
    if limit.current.is_some_and(|current| current < wanted) {
        limit.current = Some(wanted);
        // Shallow trees still work within the original limit.
        let _ = setrlimit(Resource::Nofile, limit);
    }
}

fn report_outcome(cli: &Cli) -> ExitCode {
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if is_broken_pipe(err.as_ref()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("rdu: {}", escape_name(&err.to_string()));
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> Fallible {
    let (tree, rescan) = match &cli.input_file {
        Some(path) if path == "-" => (report::import(io::stdin().lock())?, None),
        Some(path) => (report::import(File::open(path)?)?, None),
        None => {
            let scan = cli.scanner()?;
            let tree = with_progress(cli, &scan)?;
            let rescan: Rescan = Box::new(move || scan(&Progress::default()));
            (tree, Some(rescan))
        }
    };
    let size_format = cli.size_format();

    if cli.web {
        if tree.stats.flag.is_incomplete() {
            eprintln!("rdu: scan incomplete: unreadable paths were skipped");
        }
        let settings = web::Settings {
            apparent: cli.show_apparent_size,
            si: cli.si,
        };
        return Ok(web::run(&tree, &settings)?);
    }

    if cli.interactive() {
        let first = tree.stats.flag;
        let session = Session::new(tree, cli.show_apparent_size, rescan)?;
        let last = tui::run(session, size_format)?;
        return ensure_complete(first).and(ensure_complete(last));
    }

    let stdout = io::stdout();
    let color = !cli.no_color && stdout.is_terminal();
    let mut out = BufWriter::new(stdout.lock());

    if let Some(destination) = &cli.output_file {
        let attributes = match &cli.output_attrs {
            Some(spec) => report::Attributes::parse(spec)?,
            None => report::Attributes::ALL,
        };
        if destination == "-" {
            write_report(&tree, &mut out, attributes)?;
        } else {
            write_report(
                &tree,
                BufWriter::new(File::create(destination)?),
                attributes,
            )?;
        }
        return ensure_complete(tree.stats.flag);
    }

    let mut printer = Printer::new(&mut out, size_format, color);
    printer.apparent = cli.show_apparent_size;
    printer.show_item_count = cli.show_item_count;
    printer.reverse = cli.reverse_sort;

    match (cli.top, cli.depth, cli.summarize) {
        (Some(n), _, _) => printer.top(&tree, n)?,
        (_, Some(depth), _) => printer.depth(&tree, depth)?,
        (_, _, true) => printer.summary(&tree)?,
        _ => printer.dir(&tree)?,
    }

    out.flush()?;
    ensure_complete(tree.stats.flag)
}

fn write_report(
    tree: &tree::Dir,
    mut writer: impl Write,
    attributes: report::Attributes,
) -> io::Result<()> {
    let timestamp = jiff::Timestamp::now().as_second();
    report::export(
        tree,
        &mut writer,
        attributes,
        env!("CARGO_PKG_VERSION"),
        timestamp,
    )?;
    writer.flush()
}

fn ensure_complete(flag: tree::Flag) -> Fallible {
    if flag.is_incomplete() {
        Err(io::Error::other("scan incomplete: unreadable paths were skipped").into())
    } else {
        Ok(())
    }
}

/// Runs a scan, showing progress on stderr unless it is suppressed.
fn with_progress(
    cli: &Cli,
    scan: impl FnOnce(&Progress) -> io::Result<tree::Dir>,
) -> io::Result<tree::Dir> {
    if cli.no_progress || !io::stderr().is_terminal() {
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
            "\r\u{1b}[K {} {} items, {} — {}",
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

fn is_broken_pipe(err: &(dyn Error + 'static)) -> bool {
    err.downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_paths_are_escaped_before_elision() {
        let shown = elide(&escape_name("/tmp/a\n\u{1b}\u{202e}"), 60);
        assert_eq!(shown, r"/tmp/a\n\x1b\u{202e}");
    }

    #[test]
    fn incomplete_trees_return_an_error() {
        let mut tree = tree::Dir::new("/tmp/root");
        tree.stats.flag = tree::Flag::ChildUnreadable;
        assert!(ensure_complete(tree.stats.flag).is_err());
    }

    #[test]
    fn writing_a_report_propagates_flush_errors() {
        struct FlushError;
        impl Write for FlushError {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::other("flush failed"))
            }
        }
        let error =
            write_report(&tree::Dir::new("root"), FlushError, report::Attributes::ALL).unwrap_err();
        assert_eq!(error.to_string(), "flush failed");
    }
}
