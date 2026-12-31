//! Entries of one directory.

use std::cell::RefCell;
use std::ffi::{CStr, OsStr};
use std::io;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;

use rustix::fd::OwnedFd;
use rustix::fs::{FileType, RawDir};
use smallvec::SmallVec;

use crate::filter::Filters;

/// Buffer size for `getdents64`.
const DENTS_BUFFER: usize = 32 * 1024;

thread_local! {
    /// Per-worker `getdents64` buffer.
    static DENTS: RefCell<Box<[MaybeUninit<u8>]>> =
        RefCell::new(Box::new([MaybeUninit::uninit(); DENTS_BUFFER]));
}

/// A subdirectory name in a [`Listing`].
#[derive(Clone, Copy)]
pub struct Subdir {
    pub name: u32,
    /// The filesystem did not say what this entry is, so it may be a file.
    pub untyped: bool,
}

/// A directory's entries. Names are offsets into a single allocation, where
/// each ends with NUL.
#[derive(Default)]
pub struct Listing {
    names: SmallVec<u8, 64>,
    /// Entries to `statx`.
    pub files: SmallVec<u32, 16>,
    pub subdirs: SmallVec<Subdir, 8>,
    /// Entries on disk, including those a filter left out.
    pub count: usize,
}

impl Listing {
    pub fn name(&self, start: u32) -> &CStr {
        name_at(&self.names, start)
    }

    /// Puts entries in the order that decides who owns a shared inode.
    pub fn sort(&mut self) {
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

pub fn os_str(name: &CStr) -> &OsStr {
    OsStr::from_bytes(name.to_bytes())
}

/// Lists a directory, leaving out files whose names are filtered.
pub fn read_listing(dirfd: &OwnedFd, filters: &Filters) -> io::Result<Listing> {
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
