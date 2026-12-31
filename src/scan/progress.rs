//! Live counters of a scan.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

/// Live counters for the progress line, updated by every worker.
#[derive(Debug)]
pub struct Progress {
    pub items: AtomicI64,
    pub usage: AtomicI64,
    current: Mutex<PathBuf>,
    pub enabled: bool,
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

    pub fn enter(&self, path: &Path) {
        if self.enabled {
            *self.current.lock().expect("progress mutex") = path.to_path_buf();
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
