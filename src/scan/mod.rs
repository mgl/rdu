//! Parallel filesystem traversal using directory-relative `statx` calls,
//! work stealing, and continuation-based completion.

mod links;
mod pool;

use std::cell::RefCell;
use std::ffi::{CStr, OsStr};
use std::io;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rustc_hash::FxHashSet;
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{AtFlags, FileType, Mode, OFlags, RawDir, Statx, StatxFlags};
use smallvec::SmallVec;

use crate::filter::Filters;
use crate::tree::{Dir, Flag, MAX_DEPTH, Stats};

use links::{SharedFiles, Sighting};
use pool::Spawner;

/// `stat(2)` reports disk usage in 512-byte units.
const BLOCK_SIZE: i64 = 512;

/// Fields requested from `statx`.
const STATX_MASK: StatxFlags = StatxFlags::SIZE
    .union(StatxFlags::BLOCKS)
    .union(StatxFlags::MTIME)
    .union(StatxFlags::NLINK)
    .union(StatxFlags::INO)
    .union(StatxFlags::TYPE);

/// Fields needed for directory traversal.
const DIR_STATX_MASK: StatxFlags = StatxFlags::MTIME
    .union(StatxFlags::INO)
    .union(StatxFlags::BLOCKS);

/// Entry count above which `statx` work is split.
const STAT_PARALLEL_THRESHOLD: usize = 128;

/// Entries per parallel `statx` task.
const STAT_CHUNK: usize = 512;

/// Buffer size for `getdents64`.
const DENTS_BUFFER: usize = 32 * 1024;

thread_local! {
    /// Per-worker `getdents64` buffer.
    static DENTS: RefCell<Box<[MaybeUninit<u8>]>> =
        RefCell::new(Box::new([MaybeUninit::uninit(); DENTS_BUFFER]));
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Maximum depth at which entries are stored.
    pub depth_cap: Option<u32>,
    /// Report the size of a symlink's target rather than of the link itself.
    pub follow_symlinks: bool,
    /// Stay on the filesystem the scan started on.
    pub one_filesystem: bool,
}

/// Live counters for the progress line, updated by every worker.
#[derive(Debug)]
pub struct Progress {
    pub items: AtomicI64,
    pub usage: AtomicI64,
    current: Mutex<PathBuf>,
    enabled: bool,
}

impl Progress {
    pub fn new(enabled: bool) -> Self {
        Self {
            items: AtomicI64::default(),
            usage: AtomicI64::default(),
            current: Mutex::default(),
            enabled,
        }
    }

    pub fn items(&self) -> i64 {
        self.items.load(Ordering::Relaxed)
    }

    pub fn usage(&self) -> i64 {
        self.usage.load(Ordering::Relaxed)
    }

    pub fn current_dir(&self) -> PathBuf {
        self.current.lock().expect("progress mutex").clone()
    }

    fn enter(&self, path: &Path) {
        if self.enabled {
            *self.current.lock().expect("progress mutex") = path.to_path_buf();
        }
    }

    fn add_items(&self, count: usize) {
        if self.enabled {
            self.items.fetch_add(count as i64, Ordering::Relaxed);
        }
    }

    fn add_usage(&self, usage: i64) {
        if self.enabled {
            self.usage.fetch_add(usage, Ordering::Relaxed);
        }
    }

    fn reset(&self) {
        self.items.store(0, Ordering::Relaxed);
        self.usage.store(0, Ordering::Relaxed);
    }
}

impl Default for Progress {
    fn default() -> Self {
        Self::new(false)
    }
}

/// Device and inode numbers, which identify a file whatever its name.
type Identity = (u64, u64);

/// Sharded set of files shared between workers.
#[derive(Debug)]
struct IdentitySet([Mutex<FxHashSet<Identity>>; 64]);

impl IdentitySet {
    fn new() -> Self {
        Self(std::array::from_fn(|_| Mutex::default()))
    }

    /// Records the file and reports whether it was newly inserted.
    fn insert(&self, identity: Identity) -> bool {
        let shard = &self.0[identity.1 as usize % self.0.len()];
        shard.lock().expect("identity shard").insert(identity)
    }
}

/// A subdirectory name in a [`Listing`].
#[derive(Clone, Copy)]
struct Subdir {
    name: u32,
    /// The filesystem did not say what this entry is, so it may be a file.
    untyped: bool,
}

/// A directory's entries. Names are offsets into a single allocation, where
/// each ends with NUL.
#[derive(Default)]
struct Listing {
    names: SmallVec<u8, 64>,
    /// Entries to `statx`.
    files: SmallVec<u32, 16>,
    subdirs: SmallVec<Subdir, 8>,
    /// Entries on disk, including those a filter left out.
    count: usize,
}

impl Listing {
    fn name(&self, start: u32) -> &CStr {
        name_at(&self.names, start)
    }

    /// Puts entries in the order that decides who owns a shared inode.
    fn sort(&mut self) {
        let names = &self.names;
        self.files
            .sort_unstable_by_key(|&file| name_at(names, file));
        self.subdirs
            .sort_unstable_by_key(|subdir| name_at(names, subdir.name));
    }
}

fn name_at(names: &[u8], start: u32) -> &CStr {
    CStr::from_bytes_until_nul(&names[start as usize..]).expect("names end with NUL")
}

fn os_str(name: &CStr) -> &OsStr {
    OsStr::from_bytes(name.to_bytes())
}

/// A directory being read.
struct Open {
    /// Parent directory and position in its subdirectories, except for the root.
    parent: Option<(Arc<Node>, usize)>,
    depth: u32,
    dirfd: OwnedFd,
    /// Path used by progress or path filters.
    path: Option<PathBuf>,
    listing: Listing,
}

impl Open {
    /// Path below the scan root, each component NUL-terminated.
    fn location(&self) -> Vec<u8> {
        let mut names = Vec::new();
        let mut open = self;
        while let Some((parent, slot)) = &open.parent {
            open = &parent.open;
            names.push(open.listing.name(open.listing.subdirs[*slot].name));
        }
        names
            .iter()
            .rev()
            .flat_map(|name| name.to_bytes_with_nul())
            .copied()
            .collect()
    }
}

/// Result of a finished task.
enum Outcome {
    /// A child directory to keep.
    Child(Box<Dir>),
    /// Some of the directory's own files.
    Part(Box<Dir>),
    /// Totals of a child whose entries are not kept.
    Totals(Stats),
}

/// A directory waiting for its tasks: one per subdirectory, then one per chunk
/// of files.
struct Node {
    open: Open,
    /// Totals and files that need no task.
    dir: Mutex<Dir>,
    /// One slot per task, left empty when there is nothing to report.
    results: Box<[Mutex<Option<Outcome>>]>,
    pending: AtomicUsize,
}

/// Work item queued on the pool.
enum Task {
    /// Read the scan root.
    Root(Box<(Open, Dir)>),
    /// Open and read a subdirectory.
    Subdir { parent: Arc<Node>, slot: usize },
    /// `statx` a chunk of files.
    Chunk { node: Arc<Node>, chunk: usize },
}

/// Scan state shared by all workers.
struct Walk<'a> {
    filters: &'a Filters,
    options: Options,
    progress: &'a Progress,
    links: IdentitySet,
    /// Names of shared inodes, recorded when their owner must be settled later.
    shared: Option<SharedFiles>,
    duplicate_dirs: AtomicBool,
    visited_dirs: IdentitySet,
    root_device: u64,
    parallel: bool,
    root: Mutex<Option<Dir>>,
}

/// Walks `root` and returns its completed tree.
pub fn run(
    root: &Path,
    filters: &Filters,
    options: Options,
    progress: &Progress,
    workers: usize,
) -> io::Result<Dir> {
    let (dir, duplicate_dirs) = run_once(root, filters, options, progress, workers)?;
    if workers > 1 && duplicate_dirs {
        progress.reset();
        return run_once(root, filters, options, progress, 1).map(|(dir, _)| dir);
    }
    Ok(dir)
}

fn run_once(
    root: &Path,
    filters: &Filters,
    options: Options,
    progress: &Progress,
    workers: usize,
) -> io::Result<(Dir, bool)> {
    // A symlink named on the command line is always resolved.
    let dirfd = open_dir(rustix::fs::CWD, root, true)?;
    let stat = stat_dir(&dirfd)?;

    let walk = Walk::new(filters, options, progress, workers, &stat);
    let open = Open {
        parent: None,
        depth: 0,
        dirfd,
        path: Some(root.to_path_buf()),
        listing: Listing::default(),
    };
    let start = Task::Root(Box::new((open, walk.new_dir(root.as_os_str(), &stat))));
    pool::run(workers, start, |task, spawner| walk.execute(task, spawner));

    let mut dir = walk
        .root
        .into_inner()
        .expect("root result")
        .expect("finishing the last task publishes the root");
    let duplicate_dirs = walk.duplicate_dirs.into_inner();
    if let Some(shared) = walk.shared
        && !duplicate_dirs
    {
        shared.settle(&mut dir);
    }
    Ok((dir, duplicate_dirs))
}

impl<'a> Walk<'a> {
    fn new(
        filters: &'a Filters,
        options: Options,
        progress: &'a Progress,
        workers: usize,
        root: &Statx,
    ) -> Self {
        let visited_dirs = IdentitySet::new();
        visited_dirs.insert(identity(root));
        Self {
            filters,
            options,
            progress,
            links: IdentitySet::new(),
            // One worker visits names in order, and a bare total needs no owner.
            shared: (workers > 1 && options.depth_cap != Some(0)).then(SharedFiles::default),
            duplicate_dirs: AtomicBool::new(false),
            visited_dirs,
            root_device: identity(root).0,
            parallel: workers > 1,
            root: Mutex::new(None),
        }
    }

    fn execute(&self, task: Task, spawner: &Spawner<'_, Task>) {
        match task {
            Task::Root(root) => self.read(root.0, root.1, spawner),
            Task::Subdir { parent, slot } => self.enter(parent, slot, spawner),
            Task::Chunk { node, chunk } => {
                let files = node.open.listing.files.chunks(STAT_CHUNK).nth(chunk);
                let mut part = Dir::default();
                self.stat_files(&node.open, files.expect("a queued chunk"), &mut part);
                let slot = node.open.listing.subdirs.len() + chunk;
                self.deliver(node, slot, Some(Outcome::Part(Box::new(part))));
            }
        }
    }

    /// Whether the entries of a directory at `depth` are kept for display.
    fn stores(&self, depth: u32) -> bool {
        self.options.depth_cap.is_none_or(|cap| depth < cap)
    }

    /// Starts a directory with its own measurements.
    fn new_dir(&self, name: &OsStr, stat: &Statx) -> Dir {
        let mut dir = Dir::new(name);
        dir.stats.mtime = stat.stx_mtime.tv_sec;
        // Its blocks count, as in `du`, except when a filter asks for the size
        // of matching files.
        if !self.filters.selects_files() {
            match allocated_bytes(stat) {
                Some(usage) => {
                    dir.stats.usage = usage;
                    self.progress.add_usage(usage);
                }
                None => dir.stats.mark_child_unreadable(),
            }
        }
        dir
    }

    /// Visits a subdirectory and reports to its parent.
    fn enter(&self, parent: Arc<Node>, slot: usize, spawner: &Spawner<'_, Task>) {
        let open = &parent.open;
        let subdir = open.listing.subdirs[slot];
        let name = open.listing.name(subdir.name);
        if subdir.untyped && !is_dir(&open.dirfd, name) {
            let mut part = Dir::default();
            if !self.filters.skip_file(os_str(name)) {
                self.stat_files(open, &[subdir.name], &mut part);
            }
            return self.deliver(parent, slot, Some(Outcome::Part(Box::new(part))));
        }

        // Names are only needed where they will be shown.
        let name = if self.stores(open.depth) {
            os_str(name)
        } else {
            OsStr::new("")
        };
        match unless_missing(self.open_subdir(&parent, slot, name)) {
            Ok(Some((open, dir))) => self.read(open, dir, spawner),
            Ok(None) => self.deliver(parent, slot, None),
            Err(_) => {
                let outcome = self.child(&parent, unreadable(Dir::new(name)));
                self.deliver(parent, slot, Some(outcome));
            }
        }
    }

    /// Opens a subdirectory, unless the scan leaves it out.
    fn open_subdir(
        &self,
        parent: &Arc<Node>,
        slot: usize,
        shown_name: &OsStr,
    ) -> io::Result<Option<(Open, Dir)>> {
        let open = &parent.open;
        let name = open.listing.name(open.listing.subdirs[slot].name);
        let path = open
            .path
            .as_deref()
            .filter(|_| self.progress.enabled || self.filters.needs_path())
            .map(|path| path.join(os_str(name)));
        if self
            .filters
            .skip_dir(os_str(name), path.as_deref().unwrap_or(Path::new("")))
        {
            return Ok(None);
        }

        let depth = open.depth + 1;
        if depth as usize >= MAX_DEPTH {
            return Err(rustix::io::Errno::LOOP.into());
        }
        let dirfd = open_dir(&open.dirfd, name, false)?;
        let stat = stat_dir(&dirfd)?;
        if self.crosses(&stat) {
            return Ok(None);
        }
        if !self.visited_dirs.insert(identity(&stat)) {
            // Which path owns the directory must not depend on scheduling.
            self.duplicate_dirs.store(true, Ordering::Relaxed);
            return Ok(None);
        }

        let open = Open {
            parent: Some((parent.clone(), slot)),
            depth,
            dirfd,
            path,
            listing: Listing::default(),
        };
        Ok(Some((open, self.new_dir(shown_name, &stat))))
    }

    /// Reads a directory, queues its work, and returns without waiting.
    fn read(&self, mut open: Open, mut dir: Dir, spawner: &Spawner<'_, Task>) {
        if let Some(path) = &open.path {
            self.progress.enter(path);
        }
        let Ok(listing) = read_listing(&open.dirfd, self.filters) else {
            return self.publish(open.parent, unreadable(dir));
        };
        open.listing = listing;
        // The order is fixed later for several workers, and unseen in a total.
        if !self.parallel && self.options.depth_cap != Some(0) {
            open.listing.sort();
        }
        self.progress.add_items(open.listing.count);

        let files = &open.listing.files;
        let chunks = if self.parallel && files.len() >= STAT_PARALLEL_THRESHOLD {
            files.len().div_ceil(STAT_CHUNK)
        } else {
            self.stat_files(&open, files, &mut dir);
            0
        };

        let subdirs = open.listing.subdirs.len();
        let tasks = subdirs + chunks;
        if tasks == 0 {
            dir.finish(open.listing.count);
            return self.publish(open.parent, dir);
        }
        let node = Arc::new(Node {
            open,
            dir: Mutex::new(dir),
            results: (0..tasks).map(|_| Mutex::new(None)).collect(),
            pending: AtomicUsize::new(tasks),
        });
        // A worker takes its latest task first.
        for slot in (0..subdirs).rev() {
            spawner.push(Task::Subdir {
                parent: node.clone(),
                slot,
            });
        }
        for chunk in (0..chunks).rev() {
            spawner.push(Task::Chunk {
                node: node.clone(),
                chunk,
            });
        }
    }

    /// Measures some of a directory's files into `dir`.
    fn stat_files(&self, open: &Open, files: &[u32], dir: &mut Dir) {
        let store = self.stores(open.depth);
        if store {
            let bytes = files
                .iter()
                .map(|&f| open.listing.name(f).to_bytes().len())
                .sum();
            dir.reserve_files(files.len(), bytes);
        }
        let mut sightings = Vec::new();
        for &file in files {
            let name = open.listing.name(file);
            let (mut stats, shared) = match unless_missing(self.stat_file(&open.dirfd, name)) {
                Ok(Some(measured)) => measured,
                Ok(None) => continue,
                Err(_) => {
                    dir.stats.mark_child_unreadable();
                    continue;
                }
            };
            if let Some(identity) = shared {
                let charged = self.links.insert(identity);
                if self.shared.is_some() {
                    sightings.push(Sighting {
                        identity,
                        name: name.to_bytes().into(),
                        charged,
                        owned: stats,
                    });
                }
                if !charged {
                    stats.flag = Flag::HardLink;
                }
            }
            if stats.flag != Flag::HardLink {
                self.progress.add_usage(stats.usage);
            }
            if store {
                dir.push_file(os_str(name), stats);
            } else {
                dir.stats.add(&stats);
            }
        }
        if let Some(shared) = &self.shared
            && !sightings.is_empty()
        {
            shared.record(open.location(), sightings);
        }
    }

    /// Measures a file, unless the scan leaves it out. Also returns its identity
    /// when it may have several names.
    fn stat_file(
        &self,
        dirfd: &OwnedFd,
        name: &CStr,
    ) -> io::Result<Option<(Stats, Option<Identity>)>> {
        let mut stat = stat_at(dirfd, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if self.options.follow_symlinks && file_type(&stat) == FileType::Symlink {
            let target = unless_missing(stat_at(dirfd, name, AtFlags::empty()).map(Some))?;
            // Dangling links and links to directories are measured as links.
            if let Some(target) = target
                && file_type(&target) != FileType::Directory
            {
                stat = target;
            }
        }
        let modified = (stat.stx_mtime.tv_sec, i64::from(stat.stx_mtime.tv_nsec));
        if file_type(&stat) == FileType::Directory
            || self.crosses(&stat)
            || !self.filters.accepts_mtime(modified.0, modified.1)
        {
            return Ok(None);
        }

        let (size, usage) = file_sizes(dirfd, name, &stat)?;
        let mut stats = Stats::file(size, usage, modified.0);
        if file_type(&stat) != FileType::RegularFile {
            stats.flag = Flag::NotRegular;
        }
        let shared = self.options.follow_symlinks || stat.stx_nlink > 1;
        Ok(Some((stats, shared.then(|| identity(&stat)))))
    }

    /// Whether a file is on a filesystem that the scan must not enter.
    fn crosses(&self, stat: &Statx) -> bool {
        self.options.one_filesystem && identity(stat).0 != self.root_device
    }

    /// Reduces a finished directory to what its parent keeps.
    fn child(&self, parent: &Node, dir: Dir) -> Outcome {
        if self.stores(parent.open.depth) {
            Outcome::Child(Box::new(dir))
        } else {
            Outcome::Totals(dir.stats)
        }
    }

    /// Hands a finished directory to its parent, or ends the scan.
    fn publish(&self, parent: Option<(Arc<Node>, usize)>, dir: Dir) {
        match parent {
            Some((parent, slot)) => {
                let outcome = self.child(&parent, dir);
                self.deliver(parent, slot, Some(outcome));
            }
            None => *self.root.lock().expect("root result") = Some(dir),
        }
    }

    /// Fills a result slot, then finishes every directory it completes up the
    /// tree. A loop keeps deep trees from exhausting the stack.
    fn deliver(&self, mut node: Arc<Node>, mut slot: usize, mut outcome: Option<Outcome>) {
        loop {
            *node.results[slot].lock().expect("result slot") = outcome;
            if node.pending.fetch_sub(1, Ordering::AcqRel) != 1 {
                return;
            }
            let dir = node.finish();
            let Some((parent, parent_slot)) = node.open.parent.clone() else {
                return self.publish(None, dir);
            };
            outcome = Some(self.child(&parent, dir));
            (node, slot) = (parent, parent_slot);
        }
    }
}

impl Node {
    /// Merges the results once all of them have arrived.
    fn finish(&self) -> Dir {
        let mut dir = std::mem::take(&mut *self.dir.lock().expect("directory"));
        for slot in &self.results {
            match slot.lock().expect("result slot").take() {
                Some(Outcome::Child(child)) => dir.push_dir(*child),
                Some(Outcome::Part(part)) => dir.append(*part),
                Some(Outcome::Totals(totals)) => dir.stats.add(&totals),
                None => {}
            }
        }
        dir.finish(self.open.listing.count);
        dir
    }
}

/// Entries can disappear during a scan, which is not an error.
fn unless_missing<T>(result: io::Result<Option<T>>) -> io::Result<Option<T>> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result,
    }
}

fn unreadable(mut dir: Dir) -> Dir {
    dir.stats.flag = Flag::Unreadable;
    dir.finish(0);
    dir
}

fn stat_dir(dirfd: &OwnedFd) -> io::Result<Statx> {
    let flags = AtFlags::EMPTY_PATH | AtFlags::STATX_DONT_SYNC;
    Ok(rustix::fs::statx(dirfd, "", flags, DIR_STATX_MASK)?)
}

fn stat_at(dirfd: &OwnedFd, name: &CStr, flags: AtFlags) -> io::Result<Statx> {
    let flags = flags | AtFlags::STATX_DONT_SYNC;
    Ok(rustix::fs::statx(dirfd, name, flags, STATX_MASK)?)
}

fn is_dir(dirfd: &OwnedFd, name: &CStr) -> bool {
    stat_at(dirfd, name, AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|stat| file_type(&stat) == FileType::Directory)
}

/// Allocated size, unless the filesystem reports an impossible block count.
fn allocated_bytes(stat: &Statx) -> Option<i64> {
    i64::try_from(stat.stx_blocks)
        .ok()
        .and_then(|blocks| blocks.checked_mul(BLOCK_SIZE))
}

fn file_type(stat: &Statx) -> FileType {
    FileType::from_raw_mode(stat.stx_mode.into())
}

fn file_sizes(dirfd: &OwnedFd, name: &CStr, stat: &Statx) -> io::Result<(i64, i64)> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid file size or block count",
        )
    };
    let size = i64::try_from(stat.stx_size).map_err(|_| invalid())?;
    let usage = allocated_bytes(stat).ok_or_else(invalid)?;

    // Allocation can exceed length (preallocation), but not filesystem capacity.
    // Avoid extra syscalls for ordinary files, including allocation rounding.
    if usage > size.saturating_add(i64::from(stat.stx_blksize)) {
        let mut flags = OFlags::PATH | OFlags::CLOEXEC;
        if file_type(stat) == FileType::Symlink {
            flags |= OFlags::NOFOLLOW;
        }
        let fd = rustix::fs::openat(dirfd, name, flags, Mode::empty())?;
        let fs = rustix::fs::fstatvfs(&fd)?;
        let capacity = u128::from(fs.f_blocks) * u128::from(fs.f_frsize);
        if u128::from(stat.stx_blocks) * BLOCK_SIZE as u128 > capacity {
            return Err(invalid());
        }
    }
    Ok((size, usage))
}

fn open_dir(
    at: impl AsFd,
    path: impl rustix::path::Arg,
    follow_symlinks: bool,
) -> io::Result<OwnedFd> {
    let mut flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    if !follow_symlinks {
        flags |= OFlags::NOFOLLOW;
    }
    Ok(rustix::fs::openat(at, path, flags, Mode::empty())?)
}

/// Lists a directory, leaving out files whose names are filtered.
fn read_listing(dirfd: &OwnedFd, filters: &Filters) -> io::Result<Listing> {
    DENTS.with_borrow_mut(|buffer| {
        let mut raw = RawDir::new(dirfd, buffer);
        let mut listing = Listing::default();
        while let Some(entry) = raw.next() {
            let entry = entry?;
            let name = entry.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            listing.count += 1;
            let start = listing.names.len() as u32;
            match entry.file_type() {
                kind @ (FileType::Directory | FileType::Unknown) => listing.subdirs.push(Subdir {
                    name: start,
                    untyped: kind == FileType::Unknown,
                }),
                _ if filters.skip_file(os_str(name)) => continue,
                _ => listing.files.push(start),
            }
            listing
                .names
                .extend_from_slice_copy(name.to_bytes_with_nul());
        }
        Ok(listing)
    })
}

fn identity(stat: &Statx) -> Identity {
    let device = rustix::fs::makedev(stat.stx_dev_major, stat.stx_dev_minor);
    (device, stat.stx_ino)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::fs as unix_fs;

    use tempfile::TempDir;

    #[test]
    fn invalid_file_sizes_are_rejected_before_accounting() {
        let root = TempDir::new().unwrap();
        fs::write(root.path().join("file"), []).unwrap();
        let dirfd = open_dir(rustix::fs::CWD, root.path(), false).unwrap();
        let mut stat =
            rustix::fs::statx(&dirfd, c"file", AtFlags::SYMLINK_NOFOLLOW, STATX_MASK).unwrap();

        for (size, blocks) in [
            (206, 11_604_454_968_571_810),
            (288, 11_604_454_968_571_810),
            (0, i64::MAX as u64 / BLOCK_SIZE as u64 + 1),
            (0, u64::MAX),
            (u64::MAX, 0),
        ] {
            stat.stx_size = size;
            stat.stx_blocks = blocks;
            assert_eq!(
                file_sizes(&dirfd, c"file", &stat).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "size={size}, blocks={blocks}"
            );
        }
    }

    #[test]
    fn file_sizes_preserve_sparse_rounded_and_preallocated_usage() {
        let root = TempDir::new().unwrap();
        fs::write(root.path().join("file"), []).unwrap();
        let dirfd = open_dir(rustix::fs::CWD, root.path(), false).unwrap();
        let mut stat =
            rustix::fs::statx(&dirfd, c"file", AtFlags::SYMLINK_NOFOLLOW, STATX_MASK).unwrap();
        stat.stx_blksize = 4096;

        for (size, blocks) in [(1 << 40, 0), (1, 8), (0, 128)] {
            stat.stx_size = size;
            stat.stx_blocks = blocks;
            assert_eq!(
                file_sizes(&dirfd, c"file", &stat).unwrap(),
                (size as i64, blocks as i64 * BLOCK_SIZE)
            );
        }
    }

    #[test]
    fn only_missing_entries_are_ignored() {
        let missing = unless_missing::<()>(Err(io::ErrorKind::NotFound.into()));
        assert!(missing.unwrap().is_none());
        assert!(unless_missing::<()>(Err(io::ErrorKind::PermissionDenied.into())).is_err());
        assert_eq!(unless_missing(Ok(Some(1))).unwrap(), Some(1));
    }

    #[test]
    fn unreadable_directories_keep_their_name_and_flag() {
        let dir = unreadable(Dir::new("locked"));
        assert_eq!(&*dir.name, "locked");
        assert_eq!(dir.stats.flag, Flag::Unreadable);
        assert_eq!(dir.stats.items, 1);
    }

    #[test]
    fn files_are_measured_unless_they_are_out_of_scope() {
        let root = fixture();
        let dirfd = open_dir(rustix::fs::CWD, root.path(), false).unwrap();
        let stat = stat_dir(&dirfd).unwrap();
        let (filters, progress) = (Filters::default(), Progress::default());
        let options = Options {
            one_filesystem: true,
            ..Options::default()
        };
        let mut walk = Walk::new(&filters, options, &progress, 1, &stat);
        assert!(walk.stat_file(&dirfd, c"big").unwrap().is_some());
        assert!(walk.stat_file(&dirfd, c"nested").unwrap().is_none());
        assert!(walk.stat_file(&dirfd, c"missing").is_err());

        walk.root_device += 1;
        assert!(walk.stat_file(&dirfd, c"big").unwrap().is_none());
    }

    #[test]
    fn files_outside_the_time_window_are_left_out() {
        let root = TempDir::new().unwrap();
        for (name, seconds) in [("old", 1_000), ("new", 2_000)] {
            let file = fs::File::create(root.path().join(name)).unwrap();
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
            file.set_modified(time).unwrap();
        }
        let mut filters = Filters::default();
        filters.time(crate::filter::TimeWindow {
            from: Some(1_500_000_000_000),
            to: None,
        });
        let dir = scan(root.path(), &filters, Options::default());
        let names: Vec<_> = dir.entries().map(|entry| entry.name).collect();
        assert_eq!(names, ["new"]);
    }

    /// ```text
    /// root/
    ///   big          4 KiB
    ///   link_a       1 KiB   hard-linked pair, counted once
    ///   link_b               ↳
    ///   dangling ->  nowhere symlink, counted but not followed
    ///   empty/               no children
    ///   nested/
    ///     deep/
    ///       leaf     2 KiB
    ///   skipme/
    ///     junk       8 KiB
    /// ```
    fn fixture() -> TempDir {
        let root = TempDir::new().expect("temp dir");
        let path = root.path();

        fs::write(path.join("big"), vec![0u8; 4096]).unwrap();
        fs::write(path.join("link_a"), vec![0u8; 1024]).unwrap();
        fs::hard_link(path.join("link_a"), path.join("link_b")).unwrap();
        unix_fs::symlink("nowhere", path.join("dangling")).unwrap();

        fs::create_dir(path.join("empty")).unwrap();
        fs::create_dir_all(path.join("nested/deep")).unwrap();
        fs::write(path.join("nested/deep/leaf"), vec![0u8; 2048]).unwrap();
        fs::create_dir(path.join("skipme")).unwrap();
        fs::write(path.join("skipme/junk"), vec![0u8; 8192]).unwrap();

        root
    }

    fn scan(root: &Path, filters: &Filters, options: Options) -> Dir {
        scan_with(root, filters, options, false)
    }

    fn scan_with(root: &Path, filters: &Filters, options: Options, parallel: bool) -> Dir {
        let workers = if parallel { 4 } else { 1 };
        run(root, filters, options, &Progress::default(), workers).expect("scan succeeds")
    }

    #[test]
    fn progress_counters_update_when_enabled() {
        let root = fixture();
        let progress = Progress::new(true);
        let dir = run(
            root.path(),
            &Filters::default(),
            Options::default(),
            &progress,
            1,
        )
        .unwrap();

        assert_eq!(progress.items(), dir.stats.items - 1);
        assert_eq!(progress.usage(), dir.stats.usage);
    }

    /// Space allocated to a directory itself.
    fn own_blocks(path: &Path) -> i64 {
        std::os::unix::fs::MetadataExt::blocks(&fs::metadata(path).unwrap()) as i64 * BLOCK_SIZE
    }

    /// Every entry with its accounting, in a comparable order.
    fn flatten(dir: &Dir, path: &Path, out: &mut Vec<(PathBuf, Stats)>) {
        for entry in dir.entries() {
            let path = path.join(entry.fs_name);
            if let Some(child) = entry.dir {
                flatten(child, &path, out);
            }
            out.push((path, entry.stats));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
    }

    fn child<'a>(dir: &'a Dir, name: &str) -> crate::tree::Entry<'a> {
        dir.entries()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("no child named {name}"))
    }

    #[test]
    fn walks_the_whole_tree_and_counts_every_item_once() {
        let root = fixture();
        let dir = scan(root.path(), &Filters::default(), Options::default());

        assert_eq!(dir.stats.items, 11, "every item is counted exactly once");

        let counted: i64 = 4096 + 1024 + 2048 + 8192;
        assert!(
            dir.stats.size >= counted && dir.stats.size < counted + 4096,
            "apparent size {} should be the counted bytes plus small change, \
             not {} (which would mean the hard link was double-counted)",
            dir.stats.size,
            counted + 1024
        );
    }

    #[test]
    fn a_hard_linked_pair_is_charged_once() {
        let root = TempDir::new().unwrap();
        fs::write(root.path().join("a"), vec![0u8; 4096]).unwrap();
        fs::hard_link(root.path().join("a"), root.path().join("b")).unwrap();

        let dir = scan(root.path(), &Filters::default(), Options::default());
        let a = child(&dir, "a");
        let b = child(&dir, "b");
        let (first, second) = if a.stats.flag == Flag::HardLink {
            (b, a)
        } else {
            (a, b)
        };

        assert_eq!(
            first.stats.size, 4096,
            "the first sighting carries the size"
        );
        assert_eq!(second.stats.size, 4096, "and so does the second");
        assert_eq!(first.stats.flag, Flag::Ok);
        assert_eq!(
            second.stats.flag,
            Flag::HardLink,
            "the repeat is marked as already counted"
        );

        assert_eq!(dir.stats.size, 4096, "counted once, not twice");
        assert_eq!(dir.stats.usage, first.stats.usage + own_blocks(root.path()));
        assert_eq!(dir.stats.items, 3, "both names are still items");
    }

    #[test]
    fn hard_link_identity_includes_the_device() {
        let links = IdentitySet::new();
        assert!(links.insert((1, 42)));
        assert!(links.insert((2, 42)));
        assert!(!links.insert((1, 42)));
    }

    #[test]
    fn non_utf8_names_are_scanned_without_loss_or_collision() {
        let root = TempDir::new().unwrap();
        let first = OsString::from_vec(b"bad\xff".to_vec());
        let second = OsString::from_vec(b"bad\xfe".to_vec());
        fs::write(root.path().join(&first), vec![0u8; 1024]).unwrap();
        fs::write(root.path().join(&second), vec![0u8; 2048]).unwrap();

        let dir = scan(root.path(), &Filters::default(), Options::default());
        let raw_names: Vec<_> = dir
            .entries()
            .map(|entry| entry.fs_name.as_bytes().to_vec())
            .collect();
        assert!(raw_names.contains(&first.as_bytes().to_vec()));
        assert!(raw_names.contains(&second.as_bytes().to_vec()));
        assert_eq!(dir.stats.items, 3);
        assert_eq!(dir.stats.size, 3072);
    }

    #[test]
    fn large_directories_parallelize_stats_without_changing_totals() {
        let root = TempDir::new().unwrap();
        for index in 0..=STAT_PARALLEL_THRESHOLD {
            fs::write(root.path().join(format!("file{index}")), []).unwrap();
        }
        let full = scan_with(root.path(), &Filters::default(), Options::default(), true);
        let capped = scan_with(
            root.path(),
            &Filters::default(),
            Options {
                depth_cap: Some(0),
                ..Options::default()
            },
            true,
        );

        assert_eq!(full.stats.items, capped.stats.items);
        assert_eq!(full.stats.size, capped.stats.size);
        assert_eq!(full.stats.usage, capped.stats.usage);
        assert_eq!(full.entries().count(), STAT_PARALLEL_THRESHOLD + 1);
        assert_eq!(capped.entries().count(), 0);
    }

    #[test]
    fn chunked_mixed_listings_match_sequential_totals_at_every_storage_depth() {
        let root = TempDir::new().unwrap();
        for index in 0..STAT_CHUNK * 2 + 1 {
            fs::write(root.path().join(format!("file{index}.txt")), [1]).unwrap();
        }
        fs::create_dir(root.path().join("nested")).unwrap();
        fs::write(root.path().join("nested/child.txt"), [1, 2]).unwrap();
        unix_fs::symlink("file0.txt", root.path().join("link")).unwrap();
        let mut filtered = Filters::default();
        filtered.types(Some(crate::filter::TypeFilter::Only(vec!["txt".into()])));

        for filters in [&Filters::default(), &filtered] {
            for depth_cap in [None, Some(0), Some(1)] {
                let options = Options {
                    depth_cap,
                    ..Options::default()
                };
                let sequential = scan_with(root.path(), filters, options, false);
                let progress = Progress::new(true);
                let parallel = run(root.path(), filters, options, &progress, 4).unwrap();
                assert_eq!(
                    (
                        parallel.stats.size,
                        parallel.stats.usage,
                        parallel.stats.items,
                        parallel.stats.mtime,
                        parallel.stats.flag
                    ),
                    (
                        sequential.stats.size,
                        sequential.stats.usage,
                        sequential.stats.items,
                        sequential.stats.mtime,
                        sequential.stats.flag
                    )
                );
                assert_eq!(parallel.entries().count(), sequential.entries().count());
                assert_eq!(progress.items(), STAT_CHUNK as i64 * 2 + 4);
                assert_eq!(progress.usage(), parallel.stats.usage);
            }
        }
    }

    #[test]
    fn symlinks_are_counted_but_not_followed() {
        let root = fixture();
        let dir = scan(root.path(), &Filters::default(), Options::default());

        let link = child(&dir, "dangling");
        assert_eq!(link.stats.flag, Flag::NotRegular);
        assert!(!link.is_dir());
        assert!(
            link.stats.size < 100,
            "the link itself, not its (missing) target"
        );

        unix_fs::symlink("big", root.path().join("link")).unwrap();
        for (follow_symlinks, flag) in [(false, Flag::NotRegular), (true, Flag::HardLink)] {
            let options = Options {
                follow_symlinks,
                ..Options::default()
            };
            let dir = scan(root.path(), &Filters::default(), options);
            assert_eq!(child(&dir, "link").stats.flag, flag);
        }
    }

    #[test]
    fn a_symlink_loop_makes_a_followed_scan_incomplete() {
        let root = TempDir::new().unwrap();
        unix_fs::symlink("loop", root.path().join("loop")).unwrap();
        let options = Options {
            follow_symlinks: true,
            ..Options::default()
        };
        let dir = scan(root.path(), &Filters::default(), options);
        assert_eq!(dir.stats.flag, Flag::ChildUnreadable);
    }

    #[test]
    fn directory_symlinks_are_not_followed() {
        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("leaf"), vec![0u8; 1024]).unwrap();
        unix_fs::symlink(root.path(), outside.path().join("back")).unwrap();
        unix_fs::symlink(outside.path(), root.path().join("linked")).unwrap();

        let dir = scan(
            root.path(),
            &Filters::default(),
            Options {
                follow_symlinks: true,
                ..Options::default()
            },
        );
        let linked = child(&dir, "linked");
        assert!(!linked.is_dir(), "directory symlinks remain links");
        assert_eq!(linked.stats.flag, Flag::NotRegular);
        assert_eq!(
            dir.stats.items, 2,
            "root and the un-followed directory link"
        );
    }

    #[test]
    fn followed_symlinks_to_the_same_file_are_charged_once() {
        let root = TempDir::new().unwrap();
        fs::write(root.path().join("file"), vec![0u8; 4096]).unwrap();
        unix_fs::symlink("file", root.path().join("link-a")).unwrap();
        unix_fs::symlink("file", root.path().join("link-b")).unwrap();

        let dir = scan(
            root.path(),
            &Filters::default(),
            Options {
                follow_symlinks: true,
                ..Options::default()
            },
        );

        assert_eq!(
            dir.stats.size, 4096,
            "the target inode is charged only once"
        );
        assert_eq!(dir.stats.items, 4, "all three names remain visible");
        assert_eq!(
            dir.entries()
                .filter(|entry| entry.stats.flag == Flag::HardLink)
                .count(),
            2
        );
    }

    #[test]
    fn parallel_scans_assign_shared_inode_blocks_deterministically() {
        let root = TempDir::new().unwrap();
        fs::write(root.path().join("source"), vec![0u8; 4096]).unwrap();
        for name in ["d4", "d3", "d2", "d1"] {
            fs::create_dir(root.path().join(name)).unwrap();
            fs::hard_link(
                root.path().join("source"),
                root.path().join(name).join("shared"),
            )
            .unwrap();
        }
        fs::remove_file(root.path().join("source")).unwrap();

        for _ in 0..10 {
            let dir = scan_with(root.path(), &Filters::default(), Options::default(), true);
            let owner = dir
                .entries()
                .filter(|entry| entry.stats.size >= 4096)
                .map(|entry| entry.name)
                .collect::<Vec<_>>();
            assert_eq!(owner, ["d1"]);
        }
    }

    #[test]
    fn parallel_scans_with_shared_inodes_match_a_sequential_scan() {
        let root = TempDir::new().unwrap();
        let mut directories = vec![root.path().to_path_buf()];
        for name in ["b", "b/x", "b/x/deep", "a", "a!", "a/z", "c", "c/a"] {
            fs::create_dir(root.path().join(name)).unwrap();
            directories.push(root.path().join(name));
        }
        // Every file has names in several directories, at different depths.
        for file in 0..60usize {
            let source = directories[file % directories.len()].join(format!("source{file}"));
            fs::write(&source, vec![1u8; 100 + file * 97]).unwrap();
            for link in 1..=file % 4 {
                let directory = &directories[(file * 5 + link * 7) % directories.len()];
                fs::hard_link(&source, directory.join(format!("{link}-link{file}"))).unwrap();
            }
        }
        unix_fs::symlink("../source0", root.path().join("a/followed")).unwrap();

        for follow_symlinks in [false, true] {
            for depth_cap in [None, Some(0), Some(1), Some(2)] {
                let options = Options {
                    depth_cap,
                    follow_symlinks,
                    ..Options::default()
                };
                let listed = |parallel| {
                    let dir = scan_with(root.path(), &Filters::default(), options, parallel);
                    let mut entries = Vec::new();
                    flatten(&dir, Path::new(""), &mut entries);
                    (dir.stats.size, dir.stats.usage, dir.stats.items, entries)
                };
                let sequential = listed(false);
                for _ in 0..20 {
                    assert_eq!(listed(true), sequential);
                }
            }
        }
    }

    #[test]
    fn directories_charge_their_own_blocks_unless_files_are_selected() {
        let root = TempDir::new().unwrap();
        fs::create_dir(root.path().join("sub")).unwrap();
        fs::write(root.path().join("sub/file.txt"), vec![1u8; 4096]).unwrap();
        let own = own_blocks(root.path()) + own_blocks(&root.path().join("sub"));

        let mut typed = Filters::default();
        typed.types(Some(crate::filter::TypeFilter::Only(vec!["txt".into()])));
        for parallel in [false, true] {
            let all = scan_with(
                root.path(),
                &Filters::default(),
                Options::default(),
                parallel,
            );
            let selected = scan_with(root.path(), &typed, Options::default(), parallel);
            assert_eq!(all.stats.usage, selected.stats.usage + own);
            assert_eq!(all.stats.size, selected.stats.size);
        }
    }

    #[test]
    fn a_symlinked_scan_root_is_resolved() {
        let root = TempDir::new().unwrap();
        fs::create_dir(root.path().join("target")).unwrap();
        fs::write(root.path().join("target/file"), vec![0u8; 1024]).unwrap();
        unix_fs::symlink("target", root.path().join("link")).unwrap();

        let dir = scan(
            &root.path().join("link"),
            &Filters::default(),
            Options::default(),
        );
        assert_eq!(dir.stats.size, 1024);
    }

    #[test]
    fn dangling_symlinks_remain_visible_when_following() {
        let root = TempDir::new().unwrap();
        unix_fs::symlink("missing", root.path().join("dangling")).unwrap();
        let options = Options {
            follow_symlinks: true,
            ..Options::default()
        };
        let dir = scan(root.path(), &Filters::default(), options);
        assert_eq!(child(&dir, "dangling").stats.flag, Flag::NotRegular);
    }

    #[test]
    fn directory_symlinks_do_not_cross_filesystems_when_not_followed() {
        use std::os::unix::fs::MetadataExt;

        let root = TempDir::new().unwrap();
        let Ok(other) = tempfile::Builder::new()
            .prefix("rdu-cross-device-")
            .tempdir_in("/dev/shm")
        else {
            return;
        };
        if fs::metadata(root.path()).unwrap().dev() == fs::metadata(other.path()).unwrap().dev() {
            return;
        }
        fs::write(other.path().join("leaf"), vec![0u8; 1024]).unwrap();
        unix_fs::symlink(other.path(), root.path().join("linked")).unwrap();

        let dir = scan(
            root.path(),
            &Filters::default(),
            Options {
                follow_symlinks: true,
                one_filesystem: true,
                ..Options::default()
            },
        );
        let linked = child(&dir, "linked");
        assert!(!linked.is_dir());
        assert_eq!(linked.stats.flag, Flag::NotRegular);
        assert_eq!(
            dir.stats.items, 2,
            "the link itself stays on the root filesystem"
        );
    }

    #[test]
    fn empty_directories_get_the_sentinel_and_the_empty_flag() {
        let root = fixture();
        let dir = scan(root.path(), &Filters::default(), Options::default());

        let empty = child(&dir, "empty");
        assert_eq!(empty.stats.flag, Flag::Empty);
        assert_eq!(empty.stats.items, 1);
        assert_eq!(empty.stats.usage, own_blocks(&root.path().join("empty")));
        assert_eq!(empty.stats.size, crate::tree::EMPTY_DIR_SIZE);
    }

    #[test]
    fn ignored_directories_contribute_nothing() {
        let root = fixture();
        let mut filters = Filters::default();
        filters.ignore_paths(root.path(), ["skipme"]);

        let dir = scan(root.path(), &filters, Options::default());
        assert!(
            dir.entries().all(|e| e.name != "skipme"),
            "the ignored directory is absent"
        );

        let full = scan(root.path(), &Filters::default(), Options::default());
        assert_eq!(
            full.stats.size - dir.stats.size,
            child(&full, "skipme").stats.size,
            "exactly the skipped subtree drops out of the total"
        );
    }

    #[test]
    fn hidden_directories_are_ignored_at_every_depth() {
        let root = TempDir::new().unwrap();
        fs::create_dir_all(root.path().join("a/b/.hidden")).unwrap();
        fs::write(root.path().join("a/b/.hidden/file"), [1]).unwrap();
        fs::write(root.path().join("a/b/.kept"), [1]).unwrap();
        let mut filters = Filters::default();
        filters.ignore_hidden(true);

        let dir = scan(root.path(), &filters, Options::default());
        assert_eq!(dir.stats.items, 4, "root, a, b and the hidden file");
    }

    #[test]
    fn entries_of_unknown_type_are_resolved_when_visited() {
        let root = fixture();
        let options = Options::default();
        let mut typed = Filters::default();
        typed.types(Some(crate::filter::TypeFilter::Except(vec!["log".into()])));
        fs::write(root.path().join("dropped.log"), [1]).unwrap();
        for filters in [&Filters::default(), &typed] {
            let expected = scan(root.path(), filters, options);
            let progress = Progress::default();
            let dirfd = open_dir(rustix::fs::CWD, root.path(), false).unwrap();
            let stat = stat_dir(&dirfd).unwrap();
            let walk = Walk::new(filters, options, &progress, 1, &stat);

            // Some filesystems leave every type to `statx`.
            let mut listing = read_listing(&dirfd, &Filters::default()).unwrap();
            assert!(listing.subdirs.iter().all(|subdir| !subdir.untyped));
            let files = std::mem::take(&mut listing.files);
            listing.subdirs.extend(files.iter().map(|&name| Subdir {
                name,
                untyped: true,
            }));
            for subdir in &mut listing.subdirs {
                subdir.untyped = true;
            }
            listing.sort();
            let tasks = listing.subdirs.len();
            let node = Arc::new(Node {
                open: Open {
                    parent: None,
                    depth: 0,
                    dirfd,
                    path: Some(root.path().to_path_buf()),
                    listing,
                },
                dir: Mutex::new(walk.new_dir(root.path().as_os_str(), &stat)),
                results: (0..tasks).map(|_| Mutex::new(None)).collect(),
                pending: AtomicUsize::new(tasks),
            });
            for slot in 0..tasks {
                let parent = node.clone();
                pool::run(1, Task::Subdir { parent, slot }, |task, spawner| {
                    walk.execute(task, spawner)
                });
            }

            let dir = walk.root.into_inner().unwrap().expect("a finished root");
            assert_eq!(dir.stats, expected.stats);
            let listed = |dir: &Dir| {
                let mut entries = Vec::new();
                flatten(dir, Path::new(""), &mut entries);
                entries
            };
            assert_eq!(listed(&dir), listed(&expected));
        }
    }

    #[test]
    fn the_depth_cap_keeps_totals_but_drops_deep_entries() {
        let root = fixture();
        let deep = scan(root.path(), &Filters::default(), Options::default());
        let capped = scan(
            root.path(),
            &Filters::default(),
            Options {
                depth_cap: Some(1),
                ..Options::default()
            },
        );

        assert_eq!(
            capped.stats.size, deep.stats.size,
            "capping storage must not change the totals"
        );
        assert_eq!(capped.stats.items, deep.stats.items);

        let nested = child(&capped, "nested").dir.expect("nested is a directory");
        assert_eq!(
            nested.entries().count(),
            0,
            "entries below the cap are counted but not stored"
        );
        assert!(
            nested.stats.size >= 2048,
            "yet its size still includes the leaf"
        );
    }

    #[test]
    fn deep_trees_do_not_exhaust_a_worker_stack() {
        let root = TempDir::new().unwrap();
        let mut path = root.path().to_path_buf();
        for level in 0..300 {
            path.push(format!("level{level}"));
        }
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("bottom"), vec![0u8; 1024]).unwrap();

        for parallel in [false, true] {
            let dir = scan_with(
                root.path(),
                &Filters::default(),
                Options::default(),
                parallel,
            );
            assert_eq!(
                dir.stats.items, 302,
                "300 directories, the file, and the root"
            );
            assert!(dir.stats.size >= 1024, "the deepest file is still counted");
        }
    }

    #[test]
    fn type_filters_exclude_matching_files_from_the_totals() {
        let root = TempDir::new().unwrap();
        fs::write(root.path().join("keep.txt"), vec![0u8; 4096]).unwrap();
        fs::write(root.path().join("drop.log"), vec![0u8; 4096]).unwrap();

        let mut filters = Filters::default();
        filters.types(Some(crate::filter::TypeFilter::Except(vec!["log".into()])));

        let dir = scan(root.path(), &filters, Options::default());
        assert!(dir.entries().any(|e| e.name == "keep.txt"));
        assert!(dir.entries().all(|e| e.name != "drop.log"));
        assert_eq!(dir.stats.items, 2, "the root plus the one surviving file");
    }

    #[test]
    fn a_filter_accepting_every_child_does_not_empty_the_directory() {
        let root = TempDir::new().unwrap();
        fs::write(root.path().join("one.txt"), vec![0u8; 1024]).unwrap();
        fs::write(root.path().join("two.txt"), vec![0u8; 2048]).unwrap();

        let mut filters = Filters::default();
        filters.types(Some(crate::filter::TypeFilter::Only(vec!["txt".into()])));
        let dir = scan(root.path(), &filters, Options::default());

        assert_eq!(dir.stats.items, 3);
        assert_eq!(dir.entries().count(), 2);
        assert_eq!(dir.stats.size, 3072);
        assert_ne!(dir.stats.flag, Flag::Empty);
    }

    #[test]
    fn an_unreadable_directory_is_flagged_and_taints_its_parent() {
        let root = TempDir::new().unwrap();
        let locked = root.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("secret"), vec![0u8; 4096]).unwrap();
        fs::set_permissions(
            &locked,
            <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o000),
        )
        .unwrap();

        let dir = scan(root.path(), &Filters::default(), Options::default());

        if fs::read_dir(&locked).is_err() {
            assert_eq!(child(&dir, "locked").stats.flag, Flag::Unreadable);
            assert_eq!(dir.stats.flag, Flag::ChildUnreadable);
        }

        fs::set_permissions(
            &locked,
            <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
        )
        .unwrap();
    }
}
