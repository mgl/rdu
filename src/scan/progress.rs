//! Live counters of a scan.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

/// Live counters for the progress line, updated by every worker.
#[derive(Debug)]
pub struct Progress {
    pub items: AtomicI64,
    pub usage: AtomicI64,
    current: Mutex<PathBuf>,
    /// Whether `current` has been shown, so that a worker should replace it.
    shown: AtomicBool,
    enabled: bool,
}

impl Progress {
    pub fn new(enabled: bool) -> Self {
        Self {
            items: AtomicI64::default(),
            usage: AtomicI64::default(),
            current: Mutex::default(),
            shown: AtomicBool::new(true),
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
        let current = self.current.lock().expect("progress mutex").clone();
        self.shown.store(true, Ordering::Relaxed);
        current
    }

    /// Reports the directory being read. Its path is only built for the few
    /// directories that will be shown.
    pub fn enter(&self, path: impl FnOnce() -> PathBuf) {
        if self.enabled
            && self.shown.load(Ordering::Relaxed)
            && self.shown.swap(false, Ordering::Relaxed)
        {
            *self.current.lock().expect("progress mutex") = path();
        }
    }

    pub fn add_items(&self, count: usize) {
        if self.enabled {
            self.items.fetch_add(count as i64, Ordering::Relaxed);
        }
    }

    pub fn add_usage(&self, usage: i64) {
        if self.enabled {
            self.usage.fetch_add(usage, Ordering::Relaxed);
        }
    }

    pub fn reset(&self) {
        self.items.store(0, Ordering::Relaxed);
        self.usage.store(0, Ordering::Relaxed);
    }
}

impl Default for Progress {
    fn default() -> Self {
        Self::new(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_only_built_after_the_last_one_was_shown() {
        let progress = Progress::new(true);
        progress.enter(|| "first".into());
        progress.enter(|| unreachable!("the first path was not shown yet"));
        assert_eq!(progress.current_dir(), PathBuf::from("first"));
        progress.enter(|| "second".into());
        assert_eq!(progress.current_dir(), PathBuf::from("second"));

        Progress::default().enter(|| unreachable!("nothing shows it"));
    }
}
