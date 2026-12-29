//! Deterministic ownership of inodes that have several names.
//!
//! A parallel walk charges a shared inode to whichever name it meets first,
//! which depends on scheduling. The names are recorded during the walk, and the
//! charge is then moved to the name that a sequential walk would meet first.

use std::sync::{Arc, Mutex};

use crate::tree::{Correction, Dir, FileStats, Flag};

/// One name of a shared inode, found while reading a directory.
pub struct Sighting {
    pub device: u64,
    pub inode: u64,
    /// Index in the directory's listing.
    pub entry: u32,
    /// Whether the walk charged the inode to this name.
    pub charged: bool,
    /// Statistics to use when this name owns the inode.
    pub owned: FileStats,
}

struct SharedFile {
    device: u64,
    inode: u64,
    directory: Arc<[u8]>,
    name: Box<[u8]>,
    charged: bool,
    owned: FileStats,
}

/// Every name of every shared inode met during a walk.
#[derive(Default)]
pub struct SharedFiles(Mutex<Vec<SharedFile>>);

impl SharedFiles {
    /// Records names found in `directory`, whose components are NUL-terminated.
    pub fn record<'a>(
        &self,
        directory: Vec<u8>,
        sightings: Vec<Sighting>,
        name: impl Fn(u32) -> &'a [u8],
    ) {
        let directory: Arc<[u8]> = directory.into();
        let files: Vec<_> = sightings
            .into_iter()
            .map(|sighting| SharedFile {
                device: sighting.device,
                inode: sighting.inode,
                directory: directory.clone(),
                name: name(sighting.entry).into(),
                charged: sighting.charged,
                owned: sighting.owned,
            })
            .collect();
        self.0.lock().expect("shared files").extend(files);
    }

    /// Moves each charge to the first name in walk order.
    pub fn settle(self, root: &mut Dir) {
        let mut files = self.0.into_inner().expect("shared files");
        // NUL sorts before every name byte, so this places the files of a
        // directory before those of its subdirectories, each in name order.
        files.sort_unstable_by(|a, b| {
            (a.device, a.inode, &a.directory, &a.name).cmp(&(
                b.device,
                b.inode,
                &b.directory,
                &b.name,
            ))
        });

        let mut corrections = Vec::new();
        for names in files.chunk_by(|a, b| (a.device, a.inode) == (b.device, b.inode)) {
            let Some(charged) = names.iter().position(|file| file.charged) else {
                continue;
            };
            if charged == 0 {
                continue;
            }
            let (owner, previous) = (&names[0], &names[charged]);
            corrections.push(Correction {
                directory: owner.directory.clone(),
                name: owner.name.clone(),
                size: owner.owned.size,
                usage: owner.owned.usage,
                flag: owner.owned.flag,
            });
            corrections.push(Correction {
                directory: previous.directory.clone(),
                name: previous.name.clone(),
                size: -previous.owned.size,
                usage: -previous.owned.usage,
                flag: Flag::HardLink,
            });
        }
        corrections.sort_unstable_by(|a, b| a.directory.cmp(&b.directory));
        root.correct(&corrections);
    }
}
