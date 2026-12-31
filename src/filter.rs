//! Rules that decide whether an entry is counted.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt::Display;
use std::ops::RangeInclusive;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use jiff::civil::{Date, Time};
use jiff::{SignedDuration, Span, Timestamp, ZonedDateTime};
use regex::Regex;

/// Which file extensions are counted.
#[derive(Debug)]
pub enum TypeFilter {
    /// Count only these extensions.
    Only(Vec<String>),
    /// Count everything except these extensions.
    Except(Vec<String>),
}

impl TypeFilter {
    fn accepts(&self, name: &str) -> bool {
        let extension = name.rsplit_once('.').map_or("", |(_, ext)| ext);
        match self {
            Self::Only(types) => types.iter().any(|t| t.eq_ignore_ascii_case(extension)),
            Self::Except(types) => !types.iter().any(|t| t.eq_ignore_ascii_case(extension)),
        }
    }
}

const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// Inclusive modification times, in Unix nanoseconds.
pub type TimeWindow = RangeInclusive<i128>;

/// Builds a window from the absolute and relative time flags, if there are any.
pub fn time_window(
    since: Option<&str>,
    until: Option<&str>,
    max_age: Option<&str>,
    min_age: Option<&str>,
    now: &ZonedDateTime,
) -> Result<Option<TimeWindow>, String> {
    let bounds = |instant: Option<&str>, time, age: Option<&str>| {
        [
            instant.map(|value| parse_instant(value, time, now)),
            age.map(|value| Ok(now.timestamp().as_nanosecond() - parse_age(value)?.as_nanos())),
        ]
        .into_iter()
        .flatten()
        .collect::<Result<Vec<i128>, String>>()
    };
    let from = bounds(since, Time::MIN, max_age)?.into_iter().max();
    let to = bounds(until, Time::MAX, min_age)?.into_iter().min();
    Ok((from.is_some() || to.is_some())
        .then(|| from.unwrap_or(i128::MIN)..=to.unwrap_or(i128::MAX)))
}

/// Parses an RFC 3339 timestamp, or a local date taken at `time`.
fn parse_instant(value: &str, time: Time, now: &ZonedDateTime) -> Result<i128, String> {
    if let Ok(timestamp) = value.parse::<Timestamp>() {
        return Ok(timestamp.as_nanosecond());
    }
    let date: Date = value
        .parse()
        .map_err(|_| format!("`{value}` is neither an RFC 3339 timestamp nor a YYYY-MM-DD date"))?;
    date.to_datetime(time)
        .to_zoned_datetime(now.time_zone().clone())
        .map(|zoned| zoned.timestamp().as_nanosecond())
        .map_err(|err| format!("`{value}` has no valid local time: {err}"))
}

/// Parses durations such as `7d`, `2h30m`, and `1y2mo`. A year is 365 days and a
/// month is 30 days.
fn parse_age(value: &str) -> Result<SignedDuration, String> {
    let invalid = |reason: &dyn Display| format!("`{value}` is not a valid duration: {reason}");
    let span: Span = value.trim().parse().map_err(|err| invalid(&err))?;
    if span.is_negative() {
        return Err(invalid(&"it is negative"));
    }
    let days = i64::from(span.get_years()) * 365
        + i64::from(span.get_months()) * 30
        + i64::from(span.get_weeks()) * 7
        + i64::from(span.get_days());
    let time = span.years(0).months(0).weeks(0).days(0);
    SignedDuration::try_from(time)
        .map(|time| time + SignedDuration::from_hours(days * 24))
        .map_err(|err| invalid(&err))
}

/// Splits a comma-separated list of regular expressions.
///
/// Commas that are escaped or inside brackets are part of a pattern.
pub fn split_patterns(list: &str) -> Vec<&str> {
    let mut patterns = Vec::new();
    let mut start = 0;
    let mut nesting = 0usize;
    // Classes can contain classes, and a class can start with a literal `]`.
    let mut classes = 0usize;
    let mut class_start = 0;
    let mut escaped = false;
    for (index, ch) in list.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' => {
                classes += 1;
                class_start = index + 1;
            }
            ']' if matches!(&list[class_start..index], "" | "^") => {}
            ']' => classes = classes.saturating_sub(1),
            _ if classes > 0 => {}
            '(' | '{' => nesting += 1,
            ')' | '}' => nesting = nesting.saturating_sub(1),
            ',' if nesting == 0 => {
                patterns.push(&list[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    patterns.push(&list[start..]);
    patterns
}

/// The complete set of inclusion rules for one scan.
#[derive(Debug, Default)]
pub struct Filters {
    ignored_paths: HashSet<PathBuf>,
    ignored_pattern: Option<Regex>,
    ignore_hidden: bool,
    types: Option<TypeFilter>,
    time: Option<TimeWindow>,
}

impl Filters {
    /// Registers directories to skip.
    pub fn ignore_paths(&mut self, root: &Path, paths: &[PathBuf]) -> &mut Self {
        for path in paths {
            // An absolute path replaces the root.
            if let Ok(absolute) = std::path::absolute(root.join(path)) {
                self.ignored_paths.insert(normalize_path(&absolute));
            }
        }
        self
    }

    /// Skips directories whose full path matches any of these patterns.
    pub fn ignore_patterns(&mut self, patterns: &[String]) -> Result<&mut Self, String> {
        if patterns.is_empty() {
            return Ok(self);
        }
        let alternatives: Vec<String> = patterns.iter().map(|p| format!("({p})")).collect();
        let combined = format!("^(?:{})$", alternatives.join("|"));
        self.ignored_pattern =
            Some(Regex::new(&combined).map_err(|err| format!("invalid ignore pattern: {err}"))?);
        Ok(self)
    }

    pub fn ignore_hidden(&mut self, value: bool) -> &mut Self {
        self.ignore_hidden = value;
        self
    }

    pub fn types(&mut self, filter: Option<TypeFilter>) -> &mut Self {
        self.types = filter;
        self
    }

    pub fn time(&mut self, window: Option<TimeWindow>) -> &mut Self {
        self.time = window;
        self
    }

    pub(crate) fn needs_path(&self) -> bool {
        !self.ignored_paths.is_empty() || self.ignored_pattern.is_some()
    }

    /// Whether files are filtered individually, by type or by time.
    pub(crate) fn selects_files(&self) -> bool {
        self.types.is_some() || self.time.is_some()
    }

    pub fn skip_dir(&self, name: &OsStr, path: &Path) -> bool {
        if self.ignore_hidden && is_hidden(name) {
            return true;
        }
        if !self.ignored_paths.is_empty() && self.ignored_paths.contains(&normalize_path(path)) {
            return true;
        }
        self.ignored_pattern
            .as_ref()
            .is_some_and(|re| re.is_match(&path.to_string_lossy()))
    }

    /// Rejects a file by name before `stat`.
    pub fn skip_file(&self, name: &OsStr) -> bool {
        self.types
            .as_ref()
            .is_some_and(|types| !types.accepts(&name.to_string_lossy()))
    }

    pub fn accepts_mtime(&self, seconds: i64, nanoseconds: i64) -> bool {
        self.time.as_ref().is_none_or(|window| {
            window.contains(&(i128::from(seconds) * NANOS_PER_SECOND + i128::from(nanoseconds)))
        })
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    let rooted = path.is_absolute();
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if normalized.file_name().is_some() {
                    normalized.pop();
                } else if !rooted {
                    normalized.push("..");
                }
            }
            Component::RootDir | Component::Prefix(_) | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }

    normalized
}

fn is_hidden(name: &OsStr) -> bool {
    name.as_bytes().first() == Some(&b'.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_lists_split_only_on_top_level_commas() {
        for (list, expected) in [
            ("a,b", vec!["a", "b"]),
            (
                ".*/cache[0-9]{1,3},.*/tmp",
                vec![".*/cache[0-9]{1,3}", ".*/tmp"],
            ),
            ("(a,b|c),[x,(],d", vec!["(a,b|c)", "[x,(]", "d"]),
            (r"a\,b,c", vec![r"a\,b", "c"]),
            ("one", vec!["one"]),
            ("[[:digit:],]x,b", vec!["[[:digit:],]x", "b"]),
            ("[],],b", vec!["[],]", "b"]),
            ("[^],],b", vec!["[^],]", "b"]),
            ("[^^],b", vec!["[^^]", "b"]),
            ("],b", vec!["]", "b"]),
        ] {
            assert_eq!(split_patterns(list), expected, "{list}");
        }
    }

    #[test]
    fn ages_accept_compound_and_reject_nonsense() {
        for (value, seconds) in [
            ("30s", 30),
            ("5m", 300),
            ("2h30m", 2 * 3600 + 1800),
            ("1.5h", 5400),
            (" 7d ", 7 * 86400),
            ("1w", 7 * 86400),
            ("1mo", 30 * 86400),
            ("1y2mo", (365 + 2 * 30) * 86400),
            ("1w1d1h", 8 * 86400 + 3600),
        ] {
            let expected = SignedDuration::from_secs(seconds);
            assert_eq!(parse_age(value), Ok(expected), "{value}");
        }
        for value in ["7", "d", "7x", "", "-7d", "7d ago", "9223372036854775807m"] {
            assert!(parse_age(value).is_err(), "{value}");
        }
    }

    fn noon() -> ZonedDateTime {
        "2026-08-21T12:00:00+00:00[UTC]".parse().unwrap()
    }

    #[test]
    fn time_windows_combine_absolute_and_relative_flags() {
        let now = noon().timestamp().as_nanosecond();
        let hour = 3600 * NANOS_PER_SECOND;
        let day = 24 * hour;
        let window = |since, until, max_age, min_age| {
            time_window(since, until, max_age, min_age, &noon()).unwrap()
        };

        assert_eq!(window(None, None, None, None), None);
        for (window, expected) in [
            (
                window(None, None, Some("7d"), None),
                now - 7 * day..=i128::MAX,
            ),
            (
                window(None, None, None, Some("30d")),
                i128::MIN..=now - 30 * day,
            ),
            (
                window(Some("2026-08-20"), Some("2026-08-21"), None, None),
                now - 36 * hour..=now + 12 * hour - 1,
            ),
            // The narrower of two bounds applies.
            (
                window(
                    Some("2026-08-20"),
                    Some("2026-08-21"),
                    Some("1d"),
                    Some("1h"),
                ),
                now - day..=now - hour,
            ),
            (
                window(
                    Some("2026-08-20"),
                    Some("2026-08-19"),
                    Some("9d"),
                    Some("0s"),
                ),
                now - 36 * hour..=now - 36 * hour - 1,
            ),
        ] {
            assert_eq!(window, Some(expected));
        }
        assert!(time_window(Some("nope"), None, None, None, &noon()).is_err());
    }

    #[test]
    fn time_filters_keep_subsecond_precision() {
        let since = Some("2026-08-21T12:00:00.75Z");
        let mut filters = Filters::default();
        filters.time(time_window(since, None, None, None, &noon()).unwrap());
        let second = noon().timestamp().as_second();

        assert!(!filters.accepts_mtime(second, 500_000_000));
        assert!(filters.accepts_mtime(second, 750_000_000));
    }

    #[test]
    fn type_filters_match_on_extension_case_insensitively() {
        let only = TypeFilter::Only(vec!["yaml".into(), "json".into()]);
        assert!(only.accepts("config.yaml"));
        assert!(only.accepts("CONFIG.JSON"));
        assert!(!only.accepts("notes.txt"));
        assert!(!only.accepts("README"));

        let except = TypeFilter::Except(vec!["log".into()]);
        assert!(except.accepts("notes.txt"));
        assert!(!except.accepts("server.log"));
    }

    #[test]
    fn directories_are_skipped_by_name_path_and_pattern() {
        let mut filters = Filters::default();
        filters
            .ignore_hidden(true)
            .ignore_paths(Path::new("/home/me"), &["/proc".into(), "/sys".into()])
            .ignore_patterns(&[r".*/node_modules".into()])
            .unwrap();

        assert!(filters.skip_dir(OsStr::new(".git"), Path::new("/home/me/.git")));
        assert!(filters.skip_dir(OsStr::new("proc"), Path::new("/proc")));
        assert!(filters.skip_dir(
            OsStr::new("node_modules"),
            Path::new("/srv/app/node_modules")
        ));
        assert!(!filters.skip_dir(OsStr::new("src"), Path::new("/srv/app/src")));
    }

    #[test]
    fn relative_ignored_paths_are_resolved_from_the_scan_root() {
        let mut filters = Filters::default();
        filters.ignore_paths(Path::new("/srv/app"), &["./tmp/../tmp".into()]);

        assert!(filters.skip_dir(OsStr::new("tmp"), Path::new("/srv/app/tmp")));
        assert!(filters.skip_dir(OsStr::new("tmp"), Path::new("/srv/app/../app/tmp")));
        assert!(!filters.skip_dir(OsStr::new("tmp"), Path::new("/other/tmp")));
    }
}
