//! Command-line options and the scan they describe.

use std::error::Error;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};

use clap::Parser;

use crate::filter::{self, Filters, TypeFilter};
use crate::format::SizeFormat;
use crate::scan::{self, Options, Progress};
use crate::tree::Dir;

#[derive(Parser, Debug)]
#[command(
    name = "rdu",
    version,
    about = "Very fast disk usage analyzer",
    max_term_width = 100
)]
pub struct Cli {
    /// Directory to analyze.
    #[arg(default_value = ".")]
    path: PathBuf,

    /// Show apparent size instead of disk usage.
    #[arg(short = 'a', long)]
    pub show_apparent_size: bool,

    /// Show the number of items in each directory.
    #[arg(short = 'C', long)]
    pub show_item_count: bool,

    /// Print only the total for the given path.
    #[arg(short, long, conflicts_with_all = ["top", "depth"])]
    pub summarize: bool,

    /// Show only the largest N files anywhere in the tree.
    #[arg(short, long, value_name = "N", conflicts_with = "depth")]
    pub top: Option<usize>,

    /// Show the directory structure down to this depth.
    #[arg(long, value_name = "N")]
    pub depth: Option<u32>,

    /// List smallest first.
    #[arg(long)]
    pub reverse_sort: bool,

    /// Do not colorize the output.
    #[arg(short = 'c', long)]
    pub no_color: bool,

    /// Use decimal SI prefixes (kB, MB) instead of binary ones (KiB, MiB).
    #[arg(long)]
    pub si: bool,

    /// Print raw byte counts with no unit.
    #[arg(long, conflicts_with_all = ["si", "show_in_kib"])]
    no_prefix: bool,

    /// Report every size in KiB (or kB with --si).
    #[arg(short = 'k', long)]
    show_in_kib: bool,

    /// Do not show scan progress.
    #[arg(short = 'p', long)]
    pub no_progress: bool,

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
    pub output_file: Option<String>,

    /// Export only these attributes: name, asize, dsize, items, mtime, notreg.
    #[arg(long, value_name = "ATTRS", requires = "output_file")]
    pub output_attrs: Option<String>,

    /// Read a previous analysis from a JSON file, or from stdin with `-`.
    #[arg(short = 'f', long, value_name = "FILE")]
    pub input_file: Option<String>,

    /// Use at most this many cores.
    #[arg(short = 'm', long, value_name = "N")]
    max_cores: Option<usize>,

    /// Scan with a single thread, for rotating disks.
    #[arg(long, conflicts_with = "max_cores")]
    sequential: bool,

    /// Print to stdout instead of opening the browser.
    #[arg(short = 'n', long)]
    non_interactive: bool,

    /// Show the result as a map in a web browser, on this machine only.
    ///
    /// The page is read-only, and works until you press Ctrl-C.
    #[arg(short, long, conflicts_with_all = [
        "non_interactive", "summarize", "top", "depth", "output_file",
        "show_item_count", "reverse_sort", "no_prefix", "show_in_kib",
    ])]
    pub web: bool,
}

/// Names the file that an error is about.
pub fn about(path: &Path) -> impl FnOnce(io::Error) -> io::Error {
    move |err| io::Error::new(err.kind(), format!("{}: {err}", path.display()))
}

impl Cli {
    /// Returns whether interactive output should be used.
    pub fn interactive(&self) -> bool {
        !self.non_interactive
            && self.output_file.is_none()
            && !self.summarize
            && self.top.is_none()
            && self.depth.is_none()
            && io::stdout().is_terminal()
    }

    pub fn size_format(&self) -> SizeFormat {
        SizeFormat::new(self.si, self.no_prefix, self.show_in_kib)
    }

    /// Prepares the requested scan, which can then be run several times.
    pub fn scanner(
        &self,
    ) -> Result<impl Fn(&Progress) -> io::Result<Dir> + Send + use<>, Box<dyn Error>> {
        let root = std::path::absolute(&self.path)?;
        let filters = self.filters(&root)?;
        let options = Options {
            depth_cap: self.depth_cap(),
            follow_symlinks: self.follow_symlinks,
            one_filesystem: self.no_cross,
        };
        let workers = self.workers();
        Ok(move |progress: &Progress| {
            scan::run(&root, &filters, options, progress, workers).map_err(about(&root))
        })
    }

    fn workers(&self) -> usize {
        match (self.sequential, self.max_cores) {
            (true, _) => 1,
            (_, Some(cores)) => cores.max(1),
            // Metadata walks benefit from several lookups in flight per core.
            _ => std::thread::available_parallelism()
                .map_or(1, |cores| cores.get().saturating_mul(4).min(64)),
        }
    }

    /// Returns the storage depth needed by the selected output.
    fn depth_cap(&self) -> Option<u32> {
        if self.interactive() || self.web || self.output_file.is_some() || self.top.is_some() {
            None
        } else if self.summarize {
            Some(0)
        } else {
            Some(self.depth.unwrap_or(1))
        }
    }

    fn filters(&self, root: &Path) -> Result<Filters, Box<dyn Error>> {
        let mut patterns: Vec<String> = self
            .ignore_dirs_pattern
            .iter()
            .flat_map(|list| filter::split_patterns(list))
            .map(str::to_owned)
            .collect();
        if let Some(path) = &self.ignore_from {
            let lines = std::fs::read_to_string(path).map_err(about(path))?;
            let lines = lines.lines().map(str::trim).filter(|line| !line.is_empty());
            patterns.extend(lines.map(str::to_owned));
        }
        let types = match (&*self.include_types, &*self.exclude_type) {
            ([], []) => None,
            ([], types) => Some(TypeFilter::Except(types.to_vec())),
            (types, _) => Some(TypeFilter::Only(types.to_vec())),
        };
        let window = filter::time_window(
            self.since.as_deref(),
            self.until.as_deref(),
            self.max_age.as_deref(),
            self.min_age.as_deref(),
            &jiff::ZonedDateTime::now(),
        )?;

        let mut filters = Filters::default();
        filters
            .ignore_hidden(self.no_hidden)
            .ignore_paths(root, &self.ignore_dirs)
            .ignore_patterns(&patterns)?
            .types(types)
            .time(window);
        Ok(filters)
    }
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
             <!-- Generated from src/cli.rs: UPDATE_DOCS=1 cargo test options_page -->\n\n\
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
    fn explicit_worker_counts_preserve_the_single_worker_floor() {
        for (args, expected) in [
            (vec!["rdu", "--sequential"], 1),
            (vec!["rdu", "--max-cores", "0"], 1),
            (vec!["rdu", "--max-cores", "8"], 8),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(cli.workers(), expected);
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
            (vec!["rdu", "--web"], None),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(cli.depth_cap(), expected);
        }
    }
}
