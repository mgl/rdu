//! rdu — a very fast disk usage analyzer.

mod delete;
mod filter;
mod format;
mod output;
mod report;
mod scan;
mod session;
mod tree;
mod tui;

use std::error::Error;
use std::fs::File;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::Parser;

use filter::{Filters, TimeWindow, TypeFilter};
use format::{SizeFormat, escape_name, format_number, format_size};
use output::Printer;
use scan::{Options, Progress};
use session::Session;

/// The allocator of musl, used by the released binaries, serializes the workers.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

type Fallible = Result<(), Box<dyn Error>>;

#[derive(Parser, Debug)]
#[command(
    name = "rdu",
    version,
    about = "Very fast disk usage analyzer",
    max_term_width = 100
)]
struct Cli {
    /// Directory to analyze.
    #[arg(default_value = ".")]
    path: PathBuf,

    /// Show apparent size instead of disk usage.
    #[arg(short = 'a', long)]
    show_apparent_size: bool,

    /// Show the number of items in each directory.
    #[arg(short = 'C', long)]
    show_item_count: bool,

    /// Print only the total for the given path.
    #[arg(short, long, conflicts_with_all = ["top", "depth"])]
    summarize: bool,

    /// Show only the largest N files anywhere in the tree.
    #[arg(short, long, value_name = "N", conflicts_with = "depth")]
    top: Option<usize>,

    /// Show the directory structure down to this depth.
    #[arg(long, value_name = "N")]
    depth: Option<u32>,

    /// List smallest first.
    #[arg(long)]
    reverse_sort: bool,

    /// Do not colorize the output.
    #[arg(short = 'c', long)]
    no_color: bool,

    /// Use decimal SI prefixes (kB, MB) instead of binary ones (KiB, MiB).
    #[arg(long)]
    si: bool,

    /// Print raw byte counts with no unit.
    #[arg(long, conflicts_with_all = ["si", "show_in_kib"])]
    no_prefix: bool,

    /// Report every size in KiB (or kB with --si).
    #[arg(short = 'k', long)]
    show_in_kib: bool,

    /// Do not show scan progress.
    #[arg(short = 'p', long)]
    no_progress: bool,

    /// Ignore hidden directories (those beginning with a dot).
    #[arg(short = 'H', long)]
    no_hidden: bool,

    /// Paths to ignore.
    #[arg(short, long, value_name = "PATHS", value_delimiter = ',')]
    ignore_dirs: Vec<PathBuf>,

    /// Regular expressions matching paths to ignore.
    ///
    /// Separate patterns with commas. Commas inside brackets, such as `{1,3}`,
    /// or after a backslash belong to the pattern.
    #[arg(short = 'I', long, value_name = "PATTERNS")]
    ignore_dirs_pattern: Vec<String>,

    /// Read ignore patterns from a file, one per line.
    #[arg(short = 'X', long, value_name = "FILE")]
    ignore_from: Option<PathBuf>,

    /// Count only these file types, e.g. --type yaml,json.
    #[arg(
        short = 'T',
        long = "type",
        value_name = "TYPES",
        value_delimiter = ',',
        conflicts_with = "exclude_type"
    )]
    include_types: Vec<String>,

    /// Skip these file types.
    #[arg(short = 'E', long, value_name = "TYPES", value_delimiter = ',')]
    exclude_type: Vec<String>,

    /// Report the size of a file symlink's target; directory symlinks are not followed.
    #[arg(short = 'L', long)]
    follow_symlinks: bool,

    /// Do not cross filesystem boundaries.
    #[arg(short = 'x', long)]
    no_cross: bool,

    /// Count only files modified at or after this RFC 3339 timestamp or date.
    #[arg(long, value_name = "WHEN")]
    since: Option<String>,

    /// Count only files modified at or before this RFC 3339 timestamp or date.
    #[arg(long, value_name = "WHEN")]
    until: Option<String>,

    /// Count only files no older than this, e.g. 7d, 2h30m.
    #[arg(long, value_name = "DURATION")]
    max_age: Option<String>,

    /// Count only files at least this old, e.g. 30d, 1w.
    #[arg(long, value_name = "DURATION")]
    min_age: Option<String>,

    /// Write the analysis to a JSON file, or to stdout with `-`.
    #[arg(short, long, value_name = "FILE")]
    output_file: Option<String>,

    /// Export only these attributes: name, asize, dsize, items, mtime, notreg.
    #[arg(long, value_name = "ATTRS", requires = "output_file")]
    output_attrs: Option<String>,

    /// Read a previous analysis from a JSON file, or from stdin with `-`.
    #[arg(short = 'f', long, value_name = "FILE")]
    input_file: Option<String>,

    /// Use at most this many cores.
    #[arg(short = 'm', long, value_name = "N")]
    max_cores: Option<usize>,

    /// Scan with a single thread, for rotating disks.
    #[arg(long, conflicts_with = "max_cores")]
    sequential: bool,

    /// Print to stdout instead of opening the browser.
    #[arg(short = 'n', long)]
    non_interactive: bool,
}

impl Cli {
    /// Returns whether interactive output should be used.
    fn interactive(&self) -> bool {
        !self.non_interactive
            && self.output_file.is_none()
            && !self.summarize
            && self.top.is_none()
            && self.depth.is_none()
            && io::stdout().is_terminal()
    }
}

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
    let tree = match &cli.input_file {
        Some(path) if path == "-" => report::import(io::stdin().lock())?,
        Some(path) => report::import(File::open(path)?)?,
        None => analyze(cli)?,
    };

    let size_format = SizeFormat::new(cli.si, cli.no_prefix, cli.show_in_kib);

    if cli.interactive() {
        let flag = tree.stats.flag;
        let rescan: Option<session::Rescan> = if cli.input_file.is_none() {
            let root = PathBuf::from(&tree.name);
            let filters = build_filters(cli, &root)?;
            let options = scan_options(cli);
            let workers = worker_count(cli);
            Some(Box::new(move || {
                scan::run(&root, &filters, options, &Progress::default(), workers)
            }))
        } else {
            None
        };
        let session = Session::new(tree, cli.show_apparent_size, rescan)?;
        let final_flag = tui::run(session, size_format)?;
        return ensure_complete(if flag.is_incomplete() {
            flag
        } else {
            final_flag
        });
    }

    let stdout = io::stdout();
    let color = !cli.no_color && stdout.is_terminal();
    let mut out = BufWriter::new(stdout.lock());

    if let Some(destination) = &cli.output_file {
        let attributes = match &cli.output_attrs {
            Some(spec) => report::Attributes::parse(spec)?,
            None => report::Attributes::default(),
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

/// Scans the filesystem, showing progress on stderr unless it is suppressed.
fn analyze(cli: &Cli) -> Result<tree::Dir, Box<dyn Error>> {
    let root = std::path::absolute(&cli.path)?;
    let filters = build_filters(cli, &root)?;
    let options = scan_options(cli);

    let threads = worker_count(cli);
    let show_progress = !cli.no_progress && io::stderr().is_terminal();
    let progress = Progress::new(show_progress);

    let done = AtomicBool::new(false);
    let tree = std::thread::scope(|scope| {
        if show_progress {
            scope.spawn(|| report_progress(&progress, &done));
        }

        let result = scan::run(&root, &filters, options, &progress, threads);
        done.store(true, Ordering::Relaxed);
        result
    })?;

    Ok(tree)
}

fn worker_count(cli: &Cli) -> usize {
    match (cli.sequential, cli.max_cores) {
        (true, _) => 1,
        (_, Some(cores)) => cores.max(1),
        // Metadata walks benefit from several lookups in flight per core.
        _ => std::thread::available_parallelism()
            .map_or(1, |cores| cores.get().saturating_mul(4).min(64)),
    }
}

fn scan_options(cli: &Cli) -> Options {
    Options {
        depth_cap: depth_cap(cli),
        follow_symlinks: cli.follow_symlinks,
        one_filesystem: cli.no_cross,
    }
}

/// Returns the storage depth needed by the selected output.
fn depth_cap(cli: &Cli) -> Option<u32> {
    if cli.interactive() {
        return None;
    }
    match (&cli.output_file, cli.top, cli.depth, cli.summarize) {
        (Some(_), _, _, _) | (_, Some(_), _, _) => None,
        (_, _, Some(depth), _) => Some(depth),
        (_, _, _, true) => Some(0),
        _ => Some(1),
    }
}

fn build_filters(cli: &Cli, root: &Path) -> Result<Filters, Box<dyn Error>> {
    let mut filters = Filters::default();
    filters
        .ignore_hidden(cli.no_hidden)
        .ignore_paths(root, &cli.ignore_dirs);

    let mut patterns: Vec<String> = cli
        .ignore_dirs_pattern
        .iter()
        .flat_map(|list| filter::split_patterns(list))
        .map(str::to_owned)
        .collect();
    if let Some(path) = &cli.ignore_from {
        patterns.extend(
            std::fs::read_to_string(path)?
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned),
        );
    }
    filters.ignore_patterns(&patterns)?;

    let types = match (cli.include_types.is_empty(), cli.exclude_type.is_empty()) {
        (false, _) => Some(TypeFilter::Only(lowercased(&cli.include_types))),
        (_, false) => Some(TypeFilter::Except(lowercased(&cli.exclude_type))),
        _ => None,
    };
    filters.types(types);

    if cli.since.is_some() || cli.until.is_some() || cli.max_age.is_some() || cli.min_age.is_some()
    {
        let now = jiff::ZonedDateTime::now();
        filters.time(TimeWindow::parse(
            cli.since.as_deref(),
            cli.until.as_deref(),
            cli.max_age.as_deref(),
            cli.min_age.as_deref(),
            &now,
        )?);
    }

    Ok(filters)
}

fn lowercased(types: &[String]) -> Vec<String> {
    types.iter().map(|t| t.to_ascii_lowercase()).collect()
}

/// Draws progress until the scan finishes.
fn report_progress(progress: &Progress, done: &AtomicBool) {
    const SPINNER: [char; 4] = ['|', '/', '-', '\\'];
    let mut frame = 0usize;
    let mut stderr = io::stderr().lock();

    while !done.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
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

    /// Describes every option as a page of the documentation.
    fn options_page() -> String {
        use clap::CommandFactory;
        use std::fmt::Write;

        let mut command = Cli::command();
        command.build();
        let mut page = String::from(
            "---\n\
             title: Options\n\
             description: Every command-line option of rdu.\n\
             editUrl: false\n\
             ---\n\n\
             <!-- Generated from src/main.rs: UPDATE_DOCS=1 cargo test options_page -->\n\n\
             ```text\nrdu [OPTIONS] [PATH]\n```\n",
        );
        let option_name = regex::Regex::new(r"\B'?(--?[a-z]+)\b'?").unwrap();
        for arg in command.get_arguments() {
            let value = arg
                .get_value_names()
                .filter(|_| arg.is_positional() || arg.get_action().takes_values());
            let value = value.map_or(String::new(), |names| format!("<{}>", names[0]));
            let names: Vec<String> = [
                arg.get_short().map(|short| format!("-{short}")),
                arg.get_long().map(|long| format!("--{long}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            let usage = format!("{} {value}", names.join(", "));
            let help = arg.get_long_help().or(arg.get_help()).unwrap();
            // Typography would turn bare option names into dashes.
            let help = option_name
                .replace_all(&help.to_string(), "`$1`")
                .into_owned();
            let help = help.trim_end_matches('.');
            write!(page, "\n## `{}`\n\n{help}.\n", usage.trim()).unwrap();

            if arg.is_positional() {
                let default = arg.get_default_values()[0].to_string_lossy();
                write!(page, "\nDefault: `{default}`\n").unwrap();
            }
            // Each conflict is only declared on one of the two options.
            let conflicts: Vec<String> = command
                .get_arguments()
                .filter(|other| {
                    command.get_arg_conflicts_with(arg).contains(other)
                        || command.get_arg_conflicts_with(other).contains(&arg)
                })
                .filter_map(|other| other.get_long())
                .map(|long| format!("`--{long}`"))
                .collect();
            if !conflicts.is_empty() {
                write!(
                    page,
                    "\nCannot be combined with {}.\n",
                    conflicts.join(" or ")
                )
                .unwrap();
            }
        }
        page
    }

    #[test]
    fn options_page_is_current() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/docs/src/content/docs/reference/options.md"
        );
        if std::env::var_os("UPDATE_DOCS").is_some() {
            std::fs::write(path, options_page()).unwrap();
        }
        assert!(
            std::fs::read_to_string(path).unwrap() == options_page(),
            "the options changed: run UPDATE_DOCS=1 cargo test options_page"
        );
    }

    #[test]
    fn progress_paths_are_escaped_before_elision() {
        let shown = elide(&escape_name("/tmp/a\n\u{1b}\u{202e}"), 60);
        assert_eq!(shown, r"/tmp/a\n\x1b\u{202e}");
    }

    #[test]
    fn type_filters_cannot_be_combined() {
        assert!(Cli::try_parse_from(["rdu", "--type", "txt", "--exclude-type", "log"]).is_err());
    }

    #[test]
    fn output_and_size_modes_reject_conflicting_flags() {
        assert!(Cli::try_parse_from(["rdu", "--top", "1", "--depth", "1"]).is_err());
        assert!(Cli::try_parse_from(["rdu", "--summarize", "--depth", "1"]).is_err());
        assert!(Cli::try_parse_from(["rdu", "--summarize", "--top", "1"]).is_err());
        assert!(Cli::try_parse_from(["rdu", "--no-prefix", "--show-in-kib"]).is_err());
    }

    #[test]
    fn incomplete_trees_return_an_error() {
        let mut tree = tree::Dir::new("/tmp/root");
        tree.stats.flag = tree::Flag::ChildUnreadable;
        assert!(ensure_complete(tree.stats.flag).is_err());
    }

    #[test]
    fn explicit_worker_counts_preserve_the_single_worker_floor() {
        for (args, expected) in [
            (vec!["rdu", "--sequential"], 1),
            (vec!["rdu", "--max-cores", "0"], 1),
            (vec!["rdu", "--max-cores", "8"], 8),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(worker_count(&cli), expected);
        }
    }

    #[test]
    fn storage_depth_matches_the_output_layout() {
        for (args, expected) in [
            (vec!["rdu", "-n"], Some(1)),
            (vec!["rdu", "-n", "--summarize"], Some(0)),
            (vec!["rdu", "-n", "--depth", "3"], Some(3)),
            (vec!["rdu", "-n", "--top", "0"], None),
            (vec!["rdu", "-o", "-"], None),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(depth_cap(&cli), expected);
        }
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
        let error = write_report(
            &tree::Dir::new("root"),
            FlushError,
            report::Attributes::default(),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "flush failed");
    }
}
