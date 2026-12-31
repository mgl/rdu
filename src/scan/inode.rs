//! Opening, measuring and identifying files relative to their directory.

use std::ffi::CStr;
use std::io;
use std::sync::Mutex;

use rustc_hash::FxHashSet;
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{AtFlags, FileType, Mode, OFlags, Statx, StatxFlags};

/// `stat(2)` reports disk usage in 512-byte units.
pub const BLOCK_SIZE: i64 = 512;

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

/// Device and inode numbers, which identify a file whatever its name.
pub type Identity = (u64, u64);

/// Sharded set of files shared between workers.
#[derive(Debug)]
pub struct IdentitySet([Mutex<FxHashSet<Identity>>; 64]);

impl IdentitySet {
    pub fn new() -> Self {
        Self(std::array::from_fn(|_| Mutex::default()))
    }

    /// Records the file and reports whether it was newly inserted.
    pub fn insert(&self, identity: Identity) -> bool {
        let shard = &self.0[identity.1 as usize % self.0.len()];
        shard.lock().expect("identity shard").insert(identity)
    }
}

pub fn identity(stat: &Statx) -> Identity {
    let device = rustix::fs::makedev(stat.stx_dev_major, stat.stx_dev_minor);
    (device, stat.stx_ino)
}

pub fn stat_dir(dirfd: &OwnedFd) -> io::Result<Statx> {
    let flags = AtFlags::EMPTY_PATH | AtFlags::STATX_DONT_SYNC;
    Ok(rustix::fs::statx(dirfd, "", flags, DIR_STATX_MASK)?)
}

pub fn stat_at(dirfd: &OwnedFd, name: &CStr, flags: AtFlags) -> io::Result<Statx> {
    let flags = flags | AtFlags::STATX_DONT_SYNC;
    Ok(rustix::fs::statx(dirfd, name, flags, STATX_MASK)?)
}

pub fn is_dir(dirfd: &OwnedFd, name: &CStr) -> bool {
    stat_at(dirfd, name, AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|stat| file_type(&stat) == FileType::Directory)
}

/// Allocated size, unless the filesystem reports an impossible block count.
pub fn allocated_bytes(stat: &Statx) -> Option<i64> {
    i64::try_from(stat.stx_blocks)
        .ok()
        .and_then(|blocks| blocks.checked_mul(BLOCK_SIZE))
}

pub fn file_type(stat: &Statx) -> FileType {
    FileType::from_raw_mode(stat.stx_mode.into())
}

pub fn file_sizes(dirfd: &OwnedFd, name: &CStr, stat: &Statx) -> io::Result<(i64, i64)> {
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

pub fn open_dir(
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
    fn hard_link_identity_includes_the_device() {
        let links = IdentitySet::new();
        assert!(links.insert((1, 42)));
        assert!(links.insert((2, 42)));
        assert!(!links.insert((1, 42)));
    }
}
