//! rdu — a very fast disk usage analyzer.

mod cli;
mod delete;
mod filter;
mod format;
mod output;
mod progress;
mod report;
mod scan;
mod session;
mod tree;
mod tui;
mod web;

use std::error::Error;
use std::fs::File;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use clap::Parser;

use cli::{Cli, about};
use format::escape_name;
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
        Some(path) => {
            let tree = File::open(path).and_then(report::import);
            (tree.map_err(about(Path::new(path)))?, None)
        }
        None => {
            let scan = cli.scanner()?;
            let tree = progress::with_progress(cli.no_progress, &scan)?;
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
            File::create(destination)
                .and_then(|file| write_report(&tree, BufWriter::new(file), attributes))
                .map_err(about(Path::new(destination)))?;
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

fn is_broken_pipe(err: &(dyn Error + 'static)) -> bool {
    err.downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
}

#[cfg(test)]
mod tests {
    use super::*;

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
