//! A tree being explored: where the user is, how entries are listed, and which
//! ones are marked for deletion. Nothing here depends on how it is shown.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use crate::delete::Batch;
use crate::tree::{Dir, Order, SortBy, Stats};

/// Scans the root again.
pub type Rescan = Box<dyn Fn() -> io::Result<Dir> + Send>;

/// A listed child of the current directory.
#[derive(Debug, Clone)]
pub struct Row {
    /// Name for display; invalid UTF-8 is replaced.
    pub name: String,
    /// Exact filesystem name.
    pub fs_name: OsString,
    pub stats: Stats,
    /// Index in `Dir::dirs` when this is a directory.
    pub dir_index: Option<usize>,
}

/// What deleting requires. A saved report has none of it.
pub struct Live {
    batch: Batch,
    rescan: Rescan,
}

/// Result of [`Live::apply`], to be handed back to [`Session::finish_apply`].
pub struct Applied {
    live: Live,
    deleted: io::Result<usize>,
    tree: io::Result<Dir>,
}

pub struct Session {
    tree: Dir,
    /// Indices from the root to the current directory.
    path: Vec<usize>,
    sort: SortBy,
    order: Order,
    filter: String,
    /// Report apparent size rather than disk usage.
    apparent: bool,
    /// Children in display order. Sorting a huge directory is slow, so this is
    /// only rebuilt by the methods that change what is listed.
    rows: Vec<Row>,
    live: Option<Live>,
}

impl Session {
    /// Opens a tree, read-only unless it can be scanned again.
    pub fn new(tree: Dir, apparent: bool, rescan: Option<Rescan>) -> io::Result<Self> {
        let live = match rescan {
            Some(rescan) => Some(Live {
                batch: Batch::new(Path::new(&tree.name))?,
                rescan,
            }),
            None => None,
        };
        let mut session = Self {
            tree,
            path: Vec::new(),
            sort: SortBy::Usage,
            order: Order::Descending,
            filter: String::new(),
            apparent,
            rows: Vec::new(),
            live,
        };
        session.list();
        Ok(session)
    }

    pub fn tree(&self) -> &Dir {
        &self.tree
    }

    /// Current directory.
    pub fn current(&self) -> &Dir {
        self.path
            .iter()
            .fold(&self.tree, |dir, &index| &dir.dirs[index])
    }

    /// Current directory path.
    pub fn current_path(&self) -> PathBuf {
        self.path_below(PathBuf::from(&self.tree.name))
    }

    /// Current directory path below the root.
    pub fn relative_path(&self) -> PathBuf {
        self.path_below(PathBuf::new())
    }

    fn path_below(&self, mut path: PathBuf) -> PathBuf {
        let mut dir = &self.tree;
        for &index in &self.path {
            dir = &dir.dirs[index];
            path.push(&*dir.name);
        }
        path
    }

    /// Sorted and filtered children.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn sort(&self) -> (SortBy, Order) {
        (self.sort, self.order)
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn apparent(&self) -> bool {
        self.apparent
    }

    fn list(&mut self) {
        let needle = self.filter.to_lowercase();
        let sort = match self.sort {
            SortBy::Usage | SortBy::ApparentSize => SortBy::size(self.apparent),
            other => other,
        };
        self.rows = self
            .current()
            .sorted(sort, self.order)
            .into_iter()
            .filter(|entry| needle.is_empty() || entry.name.to_lowercase().contains(&needle))
            .map(|entry| Row {
                name: entry.name.into_owned(),
                fs_name: entry.fs_name.to_owned(),
                stats: entry.stats,
                dir_index: entry.dir_index,
            })
            .collect();
    }

    /// Sorts by `sort`, or reverses the order if it already is.
    pub fn sort_by(&mut self, sort: SortBy) {
        if self.sort == sort {
            self.order = self.order.reversed();
        } else {
            self.sort = sort;
            self.order = Order::Descending;
        }
        self.list();
    }

    pub fn toggle_apparent(&mut self) {
        self.apparent = !self.apparent;
        self.list();
    }

    /// Lists only names containing `filter`, whatever their case.
    pub fn set_filter(&mut self, filter: String) {
        if self.filter != filter {
            self.filter = filter;
            self.list();
        }
    }

    /// Enters the directory on a row and reports whether there was one.
    pub fn enter(&mut self, row: usize) -> bool {
        let Some(index) = self.rows.get(row).and_then(|row| row.dir_index) else {
            return false;
        };
        self.path.push(index);
        self.filter.clear();
        self.list();
        true
    }

    /// Goes to the parent directory and returns the row of the one just left.
    pub fn leave(&mut self) -> Option<usize> {
        let left = self.path.pop()?;
        self.filter.clear();
        self.list();
        self.rows.iter().position(|row| row.dir_index == Some(left))
    }

    /// Entries marked for deletion, unless the session is read-only.
    pub fn marks(&self) -> Option<&Batch> {
        self.live.as_ref().map(|live| &live.batch)
    }

    /// Marks the entry on a row for deletion, or removes its mark.
    pub fn toggle_mark(&mut self, row: usize) -> io::Result<()> {
        let parent = self.relative_path();
        if let Some(live) = &mut self.live
            && let Some(row) = self.rows.get(row)
        {
            let path = parent.join(&row.fs_name);
            live.batch.toggle(&path, row.stats.charged_usage())?;
        }
        Ok(())
    }

    pub fn clear_marks(&mut self) {
        if let Some(live) = &mut self.live {
            live.batch.clear();
        }
    }

    /// Takes what is needed to delete the marked entries, possibly on another
    /// thread. The session is read-only until [`Self::finish_apply`].
    pub fn start_apply(&mut self) -> Option<Live> {
        self.live.take()
    }

    /// Shows the new tree. Returns a report and whether everything succeeded.
    pub fn finish_apply(&mut self, applied: Applied) -> (String, bool) {
        let Applied {
            mut live,
            deleted,
            tree,
        } = applied;
        let mut message = match &deleted {
            Ok(count) => format!("Permanently deleted {count} marked entries."),
            Err(err) => format!("Deletion failed: {err}"),
        };
        let complete = match tree {
            Ok(tree) => {
                let complete = !tree.stats.flag.is_incomplete();
                live.batch.update_estimates(&tree);
                self.live = Some(live);
                self.replace_tree(tree);
                if !complete {
                    message.push_str("\nRescan incomplete: unreadable paths were skipped.");
                }
                complete
            }
            Err(err) => {
                message.push_str(&format!(
                    "\nRescan failed: {err}. Displayed totals are stale; deletion is disabled. \
                     Quit and scan again."
                ));
                self.tree.stats.mark_child_unreadable();
                false
            }
        };
        (message, deleted.is_ok() && complete)
    }

    /// Replaces the tree and stays in the same directory, or in its closest
    /// ancestor that still exists.
    fn replace_tree(&mut self, tree: Dir) {
        let path = self.relative_path();
        self.tree = tree;
        self.path.clear();
        for name in &path {
            let dirs = &self.current().dirs;
            let Some(index) = dirs.iter().position(|dir| *dir.name == *name) else {
                break;
            };
            self.path.push(index);
        }
        self.list();
    }
}

impl Live {
    /// Deletes the marked entries, then scans the root again.
    pub fn apply(mut self) -> Applied {
        let deleted = self.batch.apply();
        let tree = self
            .batch
            .validate_root()
            .and_then(|()| (self.rescan)())
            .and_then(|tree| self.batch.validate_root().map(|()| tree));
        Applied {
            live: self,
            deleted,
            tree,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::Flag;

    /// A tree with one file, which allocates less than its length.
    fn tree(root: &Path) -> Dir {
        let mut tree = Dir::new(root);
        tree.push_file("file", Stats::file(8192, 4096, 0));
        tree.finish(1);
        tree
    }

    /// Marks and deletes the only file. `rescan` describes what is left.
    fn delete_file(rescan: Rescan) -> (Session, String, bool) {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("file"), "data").unwrap();
        let mut session = Session::new(tree(root.path()), false, Some(rescan)).unwrap();
        session.toggle_mark(0).unwrap();
        assert_eq!(session.marks().unwrap().usage(), 4096);
        let live = session.start_apply().unwrap();
        assert!(session.marks().is_none(), "read-only while deleting");
        let (message, succeeded) = session.finish_apply(live.apply());
        assert!(!root.path().join("file").exists());
        (session, message, succeeded)
    }

    #[test]
    fn a_complete_rescan_replaces_the_tree() {
        let (session, message, succeeded) = delete_file(Box::new(|| {
            let mut empty = Dir::new("root");
            empty.finish(0);
            Ok(empty)
        }));
        assert!(succeeded);
        assert_eq!(message, "Permanently deleted 1 marked entries.");
        assert!(session.rows().is_empty());
        assert!(session.marks().is_some());
    }

    #[test]
    fn an_incomplete_rescan_is_reported_and_shown() {
        let (session, message, succeeded) = delete_file(Box::new(|| {
            let mut partial = Dir::new("root");
            partial.stats.mark_child_unreadable();
            Ok(partial)
        }));
        assert!(!succeeded);
        assert!(message.contains("Rescan incomplete"), "{message}");
        assert!(session.rows().is_empty());
        assert!(session.marks().is_some());
    }

    #[test]
    fn a_failed_rescan_keeps_the_stale_tree_read_only() {
        let (session, message, succeeded) =
            delete_file(Box::new(|| Err(io::Error::other("no disk"))));
        assert!(!succeeded);
        assert!(message.contains("Rescan failed: no disk"), "{message}");
        assert_eq!(session.rows().len(), 1);
        assert_eq!(session.tree().stats.flag, Flag::ChildUnreadable);
        assert!(session.marks().is_none());
    }

    #[test]
    fn the_reported_size_can_be_switched() {
        let mut session = Session::new(tree(Path::new("root")), true, None).unwrap();
        assert!(session.apparent());
        session.toggle_apparent();
        assert!(!session.apparent());
    }
}
