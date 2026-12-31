//! The scanned directory tree and its accumulated statistics.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::sync::Arc;

/// Apparent size charged to a directory with no counted children.
pub const EMPTY_DIR_SIZE: i64 = 512;

/// Most directory levels in a tree, including the root.
///
/// Rendering, exporting and freeing a tree recurse once per level, so the depth
/// must be bounded.
pub const MAX_DEPTH: usize = 16_384;

/// Longest file name in a tree. Linux allows 255 bytes.
pub const MAX_NAME: usize = u16::MAX as usize;

/// Per-item status shown in the leftmost output column.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Flag {
    /// No special status.
    #[default]
    Ok,
    /// Directory could not be read.
    Unreadable,
    /// A descendant could not be read.
    ChildUnreadable,
    /// An empty directory.
    Empty,
    /// Not a regular file.
    NotRegular,
    /// Inode was already counted elsewhere.
    HardLink,
}

impl Flag {
    /// Returns rdu's display character.
    pub fn as_char(self) -> char {
        match self {
            Self::Ok => ' ',
            Self::Unreadable => '!',
            Self::ChildUnreadable => '.',
            Self::Empty => 'e',
            Self::NotRegular => '@',
            Self::HardLink => 'H',
        }
    }

    /// Whether this item or something beneath it could not be read.
    pub fn is_incomplete(self) -> bool {
        matches!(self, Self::Unreadable | Self::ChildUnreadable)
    }
}

/// The measurements of a file, or the totals of a directory and its contents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Apparent size.
    pub size: i64,
    /// Disk usage.
    pub usage: i64,
    /// Latest modification time in Unix seconds.
    pub mtime: i64,
    /// Number of items, including this one.
    pub items: i64,
    pub flag: Flag,
}

impl Stats {
    /// An ordinary file.
    pub fn file(size: i64, usage: i64, mtime: i64) -> Self {
        Self {
            size,
            usage,
            mtime,
            items: 1,
            flag: Flag::Ok,
        }
    }

    pub fn with_flag(self, flag: Flag) -> Self {
        Self { flag, ..self }
    }

    /// Apparent size or disk usage, whichever is being reported.
    pub fn shown_size(&self, apparent: bool) -> i64 {
        if apparent { self.size } else { self.usage }
    }

    /// Size charged to this item, which a repeated hard link has not.
    pub fn charged_size(&self, apparent: bool) -> i64 {
        if self.flag == Flag::HardLink {
            0
        } else {
            self.shown_size(apparent)
        }
    }

    /// Disk usage charged to this item.
    pub fn charged_usage(&self) -> i64 {
        self.charged_size(false)
    }

    /// Adds a finished child to these totals.
    pub fn add(&mut self, child: &Stats) {
        self.items += child.items;
        self.mtime = self.mtime.max(child.mtime);
        // The bytes of a repeated hard link belong to another name.
        if child.flag != Flag::HardLink {
            self.size += child.size;
            self.usage += child.usage;
        }
        if child.flag.is_incomplete() {
            self.mark_child_unreadable();
        }
    }

    /// Records that a descendant could not be read, keeping a stronger error.
    pub fn mark_child_unreadable(&mut self) {
        if self.flag != Flag::Unreadable {
            self.flag = Flag::ChildUnreadable;
        }
    }
}

/// Change to the charge carried by one name of a shared inode.
#[derive(Debug)]
pub struct Correction {
    /// Directory below the root, each component NUL-terminated.
    pub directory: Arc<[u8]>,
    pub name: Box<[u8]>,
    pub size: i64,
    pub usage: i64,
    pub flag: Flag,
}

impl Correction {
    /// The directory component starting at byte `offset`.
    fn component(&self, offset: usize) -> &[u8] {
        let (component, _) = self.directory[offset..]
            .split_once(|&byte| byte == 0)
            .expect("components are NUL-terminated");
        component
    }
}

/// A stored file. Its name is a range of the owning [`Dir`]'s name pool.
///
/// Trees hold millions of these, so they only have what a file needs of [`Stats`].
#[derive(Clone, Debug)]
struct FileRecord {
    size: i64,
    usage: i64,
    mtime: i64,
    name_start: u32,
    name_len: u16,
    flag: Flag,
}

impl FileRecord {
    fn stats(&self) -> Stats {
        Stats::file(self.size, self.usage, self.mtime).with_flag(self.flag)
    }

    fn name<'a>(&self, names: &'a [u8]) -> &'a [u8] {
        &names[self.name_start as usize..][..self.name_len as usize]
    }
}

/// A directory and everything counted beneath it.
#[derive(Clone, Debug, Default)]
pub struct Dir {
    /// Exact filesystem name, or the root path.
    pub name: Box<OsStr>,
    pub stats: Stats,
    /// Exact file names in one allocation.
    names: Vec<u8>,
    files: Vec<FileRecord>,
    /// Child directories.
    pub dirs: Vec<Dir>,
}

/// Uniform view of a file or directory child.
#[derive(Clone, Debug)]
pub struct Entry<'a> {
    /// Name for display; invalid UTF-8 is replaced.
    pub name: Cow<'a, str>,
    /// Exact filesystem name.
    pub fs_name: &'a OsStr,
    pub stats: Stats,
    /// Index in `Dir::dirs` when this is a directory.
    pub dir_index: Option<usize>,
    /// Child directory, when present.
    pub dir: Option<&'a Dir>,
}

impl Entry<'_> {
    pub fn is_dir(&self) -> bool {
        self.dir.is_some()
    }
}

/// Which field to order children by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    #[default]
    Usage,
    ApparentSize,
    Name,
    ItemCount,
    Mtime,
}

impl SortBy {
    /// The size ordering matching the reported size.
    pub fn size(apparent: bool) -> Self {
        if apparent {
            Self::ApparentSize
        } else {
            Self::Usage
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    Ascending,
    #[default]
    Descending,
}

impl Order {
    pub fn reversed(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }

    fn apply(self, ordering: Ordering) -> Ordering {
        match self {
            Self::Ascending => ordering,
            Self::Descending => ordering.reverse(),
        }
    }
}

impl Dir {
    pub fn new(name: impl AsRef<OsStr>) -> Self {
        Self {
            name: name.as_ref().into(),
            stats: Stats {
                items: 1,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// Makes room for files whose names take `bytes` in total.
    pub fn reserve_files(&mut self, count: usize, bytes: usize) {
        self.files.reserve_exact(count);
        self.names.reserve_exact(bytes);
    }

    /// Adds a file to the totals and keeps it for display.
    pub fn push_file(&mut self, name: impl AsRef<OsStr>, stats: Stats) {
        self.stats.add(&stats);
        let name = name.as_ref().as_bytes();
        self.files.push(FileRecord {
            size: stats.size,
            usage: stats.usage,
            mtime: stats.mtime,
            name_start: self.names.len() as u32,
            name_len: name.len().try_into().expect("a name of at most 64 KiB"),
            flag: stats.flag,
        });
        self.names.extend_from_slice(name);
    }

    /// Adds a finished child directory to the totals and keeps it for display.
    pub fn push_dir(&mut self, child: Dir) {
        self.stats.add(&child.stats);
        self.dirs.push(child);
    }

    /// Moves in the totals and files of `parts`, pieces of this same directory.
    pub fn append(&mut self, parts: Vec<Dir>) {
        self.reserve_files(
            parts.iter().map(|part| part.files.len()).sum(),
            parts.iter().map(|part| part.names.len()).sum(),
        );
        for part in parts {
            self.stats.add(&part.stats);
            let offset = self.names.len() as u32;
            self.names.extend_from_slice(&part.names);
            self.files
                .extend(part.files.into_iter().map(|file| FileRecord {
                    name_start: file.name_start + offset,
                    ..file
                }));
        }
    }

    /// Moves shared-file charges between the names of an inode.
    ///
    /// `corrections` must be sorted by directory. Totals change even where the
    /// affected files are not stored.
    pub fn correct(&mut self, corrections: &[Correction]) {
        // An explicit stack keeps deep trees from exhausting the thread's own.
        let mut pending = vec![(self, corrections, 0)];
        while let Some((dir, corrections, depth)) = pending.pop() {
            for correction in corrections {
                dir.stats.size += correction.size;
                dir.stats.usage += correction.usage;
            }

            let here = corrections.partition_point(|c| c.directory.len() == depth);
            let (here, mut below) = corrections.split_at(here);
            if !here.is_empty() {
                let flags: HashMap<&[u8], Flag> = here.iter().map(|c| (&*c.name, c.flag)).collect();
                for file in &mut dir.files {
                    if let Some(&flag) = flags.get(file.name(&dir.names)) {
                        file.flag = flag;
                    }
                }
            }

            let mut children: HashMap<&[u8], &[Correction]> = HashMap::new();
            while let Some(first) = below.first() {
                let component = first.component(depth);
                let count = below.partition_point(|c| c.component(depth) == component);
                let (child, rest) = below.split_at(count);
                children.insert(component, child);
                below = rest;
            }
            if children.is_empty() {
                continue;
            }
            for child in &mut dir.dirs {
                if let Some(corrections) = children.get(child.name.as_bytes()) {
                    let depth = depth + child.name.len() + 1;
                    pending.push((child, corrections, depth));
                }
            }
        }
    }

    /// Applies the empty-directory rule after adding all children.
    pub fn finish(&mut self, child_count: usize) {
        if child_count == 0 || self.stats.items <= 1 {
            self.stats.items = 1;
            self.stats.size += EMPTY_DIR_SIZE;
            if child_count == 0 && self.stats.flag == Flag::Ok {
                self.stats.flag = Flag::Empty;
            }
        }
    }

    /// Iterates files followed by subdirectories.
    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        let files = self.files.iter().map(|file| {
            let fs_name = OsStr::from_bytes(file.name(&self.names));
            Entry {
                name: fs_name.to_string_lossy(),
                fs_name,
                stats: file.stats(),
                dir_index: None,
                dir: None,
            }
        });
        let dirs = self.dirs.iter().enumerate().map(|(index, dir)| Entry {
            name: dir.name.to_string_lossy(),
            fs_name: &dir.name,
            stats: dir.stats,
            dir_index: Some(index),
            dir: Some(dir),
        });
        files.chain(dirs)
    }

    /// Children in display order.
    pub fn sorted(&self, by: SortBy, order: Order) -> Vec<Entry<'_>> {
        let mut entries: Vec<_> = self.entries().collect();
        entries.sort_by(|a, b| order.apply(compare(a, b, by)));
        entries
    }
}

/// Compares entries by field, then by natural name order. Names that this order
/// does not separate, such as `1` and `01`, must not depend on the scan either.
fn compare(a: &Entry<'_>, b: &Entry<'_>, by: SortBy) -> Ordering {
    let primary = match by {
        SortBy::Usage => a.stats.usage.cmp(&b.stats.usage),
        SortBy::ApparentSize => a.stats.size.cmp(&b.stats.size),
        SortBy::ItemCount => a.stats.items.cmp(&b.stats.items),
        SortBy::Mtime => a.stats.mtime.cmp(&b.stats.mtime),
        SortBy::Name => Ordering::Equal,
    };
    primary
        .then_with(|| natural_order(&a.name, &b.name))
        .then_with(|| a.fs_name.cmp(b.fs_name))
}

/// Orders names like `natord::compare`, without decoding their common beginning.
///
/// A number or a run of spaces must be compared whole, so the shared part ends
/// at an ASCII character that belongs to neither.
fn natural_order(a: &str, b: &str) -> Ordering {
    let common = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    let start = a.as_bytes()[..common]
        .iter()
        .rposition(|byte| byte.is_ascii_graphic() && !byte.is_ascii_digit())
        .unwrap_or(0);
    natord::compare(&a[start..], &b[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_agrees_with_natord() {
        // Every name of up to four of these characters.
        let mut names = vec![String::new()];
        let mut start = 0;
        for _ in 0..4 {
            let end = names.len();
            for index in start..end {
                for ch in ['a', '0', '1', ' ', 'é'] {
                    names.push(format!("{}{ch}", names[index]));
                }
            }
            start = end;
        }
        for a in &names {
            for b in &names {
                assert_eq!(natural_order(a, b), natord::compare(a, b), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn the_order_of_equal_entries_does_not_depend_on_insertion() {
        let names = ["1", "01", "a b", "ab", "a  b"];
        let sorted = |names: &mut dyn Iterator<Item = &&str>| -> Vec<String> {
            let mut dir = Dir::new("root");
            names.for_each(|name| dir.push_file(name, Stats::file(1, 1, 0)));
            let entries = dir.sorted(SortBy::Usage, Order::Descending);
            entries.into_iter().map(|e| e.name.into_owned()).collect()
        };
        assert_eq!(sorted(&mut names.iter()), sorted(&mut names.iter().rev()));
    }

    #[test]
    fn display_helpers_select_the_same_size_and_order() {
        let mut dir = Dir::new("root");
        dir.push_file("sparse", Stats::file(8192, 0, 0));
        dir.push_file("allocated", Stats::file(1024, 4096, 0));
        for (apparent, total, first) in [(false, 4096, "allocated"), (true, 9216, "sparse")] {
            assert_eq!(dir.stats.shown_size(apparent), total);
            let entries = dir.sorted(SortBy::size(apparent), Order::Descending);
            assert_eq!(entries[0].name, first);
            assert_eq!(
                entries
                    .iter()
                    .map(|e| e.stats.shown_size(apparent))
                    .sum::<i64>(),
                total
            );
        }
        assert_eq!(Order::Ascending.reversed(), Order::Descending);
        assert_eq!(Order::Descending.reversed(), Order::Ascending);
    }

    #[test]
    fn only_read_errors_mark_a_tree_incomplete() {
        for flag in [
            Flag::Ok,
            Flag::Empty,
            Flag::NotRegular,
            Flag::HardLink,
            Flag::Unreadable,
            Flag::ChildUnreadable,
        ] {
            assert_eq!(
                flag.is_incomplete(),
                matches!(flag, Flag::Unreadable | Flag::ChildUnreadable)
            );
        }
    }

    fn dir_with_two_files() -> Dir {
        let mut dir = Dir::new("root");
        dir.push_file("b.txt", Stats::file(100, 4096, 20));
        dir.push_file("a.txt", Stats::file(300, 8192, 10));
        dir
    }

    #[test]
    fn file_records_stay_small() {
        assert_eq!(size_of::<FileRecord>(), 32);
    }

    #[test]
    fn stats_accumulate_as_children_are_added() {
        let dir = dir_with_two_files();
        assert_eq!(dir.stats.size, 400);
        assert_eq!(dir.stats.usage, 12288);
        assert_eq!(dir.stats.items, 3, "two files plus the directory itself");
        assert_eq!(dir.stats.mtime, 20, "the newest child mtime wins");
    }

    #[test]
    fn names_survive_interning() {
        let dir = dir_with_two_files();
        let names: Vec<_> = dir.entries().map(|e| e.name).collect();
        assert_eq!(names, ["b.txt", "a.txt"]);
    }

    #[test]
    fn empty_directory_gets_the_sentinel_size() {
        let mut dir = Dir::new("empty");
        dir.finish(0);
        assert_eq!(dir.stats.size, EMPTY_DIR_SIZE);
        assert_eq!(dir.stats.usage, 0);
        assert_eq!(dir.stats.items, 1);
        assert_eq!(dir.stats.flag, Flag::Empty);

        let mut unreadable = Dir::new("unreadable");
        unreadable.stats.flag = Flag::Unreadable;
        unreadable.finish(0);
        assert_eq!(unreadable.stats.flag, Flag::Unreadable);

        let mut filtered = Dir::new("filtered");
        filtered.finish(1);
        assert_eq!(filtered.stats.size, EMPTY_DIR_SIZE);
        assert_eq!(filtered.stats.flag, Flag::Ok, "it has a filtered file");
    }

    #[test]
    fn accepted_empty_child_does_not_empty_its_parent_while_filtering() {
        let mut dir = Dir::new("filtered");
        let mut child = Dir::new("sub");
        child.finish(0);
        dir.push_dir(child);

        dir.finish(1);
        assert_eq!(dir.stats.items, 2);
        assert_eq!(dir.stats.usage, 0);
        assert_eq!(dir.dirs.len(), 1);
    }

    #[test]
    fn raw_names_remain_distinct_when_their_display_names_collide() {
        use std::os::unix::ffi::OsStrExt;

        let mut dir = Dir::new("root");
        dir.push_file(OsStr::from_bytes(b"bad\xff"), Stats::file(1, 1, 0));
        dir.push_file(OsStr::from_bytes(b"bad\xfe"), Stats::file(1, 1, 0));

        let entries: Vec<_> = dir.entries().collect();
        assert_eq!(entries[0].name, entries[1].name);
        assert_ne!(entries[0].fs_name.as_bytes(), entries[1].fs_name.as_bytes());
    }

    #[test]
    fn appending_a_part_keeps_every_name_and_total() {
        let mut dir = dir_with_two_files();
        let mut part = Dir::default();
        part.push_file("c.txt", Stats::file(1, 2, 30));
        part.push_file("link", Stats::file(8, 8, 0).with_flag(Flag::HardLink));
        part.stats.mark_child_unreadable();
        dir.append(vec![part]);

        let names: Vec<_> = dir.entries().map(|entry| entry.name).collect();
        assert_eq!(names, ["b.txt", "a.txt", "c.txt", "link"]);
        assert_eq!(
            dir.stats,
            Stats {
                size: 401,
                usage: 12290,
                mtime: 30,
                items: 5,
                flag: Flag::ChildUnreadable,
            }
        );
    }

    #[test]
    fn unreadable_children_taint_ancestors_without_overriding_a_hard_error() {
        let mut parent = Dir::new("parent");
        let mut broken = Dir::new("broken");
        broken.stats.flag = Flag::Unreadable;
        parent.push_dir(broken);
        assert_eq!(parent.stats.flag, Flag::ChildUnreadable);

        let mut worse = Dir::new("worse");
        worse.stats.flag = Flag::Unreadable;
        let mut child = Dir::new("child");
        child.stats.flag = Flag::ChildUnreadable;
        worse.push_dir(child);
        assert_eq!(
            worse.stats.flag,
            Flag::Unreadable,
            "a hard error is not downgraded"
        );
    }

    #[test]
    fn sorting_falls_back_to_natural_name_order() {
        let mut dir = Dir::new("root");
        dir.push_file("file10", Stats::file(100, 0, 0));
        dir.push_file("file9", Stats::file(100, 0, 0));
        dir.push_file("big", Stats::file(500, 0, 0));

        let by_size = dir.sorted(SortBy::ApparentSize, Order::Descending);
        assert_eq!(by_size[0].name, "big");
        assert_eq!(by_size[1].name, "file10");
        assert_eq!(by_size[2].name, "file9");

        let by_name = dir.sorted(SortBy::Name, Order::Ascending);
        assert_eq!(
            by_name.iter().map(|e| &*e.name).collect::<Vec<_>>(),
            ["big", "file9", "file10"]
        );
    }
}
