//! Deterministic ownership of inodes that have several names.
//!
//! A parallel walk charges a shared inode to whichever name it meets first,
//! which depends on scheduling. The names are recorded during the walk, and the
//! charge is then moved to the name that a sequential walk would meet first.

use std::sync::{Arc, Mutex};

use super::inode::Identity;
use crate::tree::{Correction, Dir, Flag, Stats};

/// One name of a shared inode, found while reading a directory.
pub struct Sighting {
    pub identity: Identity,
    pub name: Box<[u8]>,
    /// Whether the walk charged the inode to this name.
    pub charged: bool,
    /// Measurements to use when this name owns the inode.
    pub owned: Stats,
}

/// Path below the scan root, each component NUL-terminated.
type Location = Arc<[u8]>;

/// Every name of every shared inode met during a walk, by directory.
#[derive(Default)]
pub struct SharedFiles(Mutex<Vec<(Location, Vec<Sighting>)>>);

impl SharedFiles {
    /// Records names found in `directory`.
    pub fn record(&self, directory: Vec<u8>, sightings: Vec<Sighting>) {
        let mut directories = self.0.lock().expect("shared files");
        directories.push((directory.into(), sightings));
    }

    /// Moves each charge to the first name in walk order.
    pub fn settle(self, root: &mut Dir) {
        let directories = self.0.into_inner().expect("shared files");
        let mut files: Vec<(&Location, &Sighting)> = directories
            .iter()
            .flat_map(|(directory, sightings)| sightings.iter().map(move |file| (directory, file)))
            .collect();
        // NUL sorts before every name byte, so this places the files of a
        // directory before those of its subdirectories, each in name order.
        files.sort_unstable_by_key(|(directory, file)| (file.identity, *directory, &file.name));

        let mut corrections = Vec::new();
        for names in files.chunk_by(|(_, a), (_, b)| a.identity == b.identity) {
            let charged = names.iter().position(|(_, file)| file.charged);
            let Some(charged @ 1..) = charged else {
                continue;
            };
            let correction = |(directory, file): (&Location, &Sighting), sign, flag| Correction {
                directory: directory.clone(),
                name: file.name.clone(),
                size: sign * file.owned.size,
                usage: sign * file.owned.usage,
                flag,
            };
            let (owner, previous) = (names[0], names[charged]);
            corrections.push(correction(owner, 1, owner.1.owned.flag));
            corrections.push(correction(previous, -1, Flag::HardLink));
        }
        corrections.sort_unstable_by(|a, b| a.directory.cmp(&b.directory));
        root.correct(&corrections);
    }
}
