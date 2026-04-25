//! Recursive cgroup-v2 directory watcher.
//!
//! Maintains a `cgroup_id → path` map, populated by an initial walk of
//! `/sys/fs/cgroup` and kept fresh by inotify on every (sub)directory.
//! The "no cgroup escapes" guarantee comes from the standard
//! add-watch-then-readdir pattern: when a CREATE event fires for a new
//! directory, we add the watch first, then walk the directory to catch
//! any children that landed before our watch.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use anyhow::{Context, Result};
use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask};
use log::{debug, warn};
use walkdir::WalkDir;

const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// Snapshot of cgroup discovery state for a single tick.
pub struct CgroupView {
    /// `cgroup_id → relative path under /sys/fs/cgroup`.
    pub id_to_path: HashMap<u64, PathBuf>,
    /// Number of inotify watches currently held.
    pub watches: usize,
    /// IDs whose directories have been seen go away (reap candidates).
    pub deleted_ids: Vec<u64>,
}

pub struct Watcher {
    inner: Arc<Mutex<Inner>>,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct Inner {
    id_to_path: HashMap<u64, PathBuf>,
    path_to_id: HashMap<PathBuf, u64>,
    wd_to_path: HashMap<WatchDescriptor, PathBuf>,
    deleted: Vec<u64>,
}

impl Inner {
    fn new() -> Self {
        Self {
            id_to_path: HashMap::new(),
            path_to_id: HashMap::new(),
            wd_to_path: HashMap::new(),
            deleted: vec![],
        }
    }

    fn record(&mut self, id: u64, path: PathBuf) {
        self.path_to_id.insert(path.clone(), id);
        self.id_to_path.insert(id, path);
    }

    fn forget_path(&mut self, path: &Path) -> Option<u64> {
        let id = self.path_to_id.remove(path)?;
        self.id_to_path.remove(&id);
        Some(id)
    }
}

fn relpath(p: &Path) -> PathBuf {
    p.strip_prefix(CGROUP_ROOT)
        .map(|s| s.to_path_buf())
        .unwrap_or_else(|_| p.to_path_buf())
}

fn add_watch_and_walk(
    inotify: &mut Inotify,
    inner: &mut Inner,
    path: &Path,
) -> Result<()> {
    let mask = WatchMask::CREATE
        | WatchMask::DELETE
        | WatchMask::MOVED_TO
        | WatchMask::MOVED_FROM;

    /* Add the watch first so we see anything that lands during readdir. */
    let wd = match inotify.watches().add(path, mask) {
        Ok(w) => w,
        Err(e) => {
            debug!("inotify add {} failed: {}", path.display(), e);
            return Ok(());
        }
    };
    inner.wd_to_path.insert(wd, path.to_path_buf());

    if let Ok(meta) = fs::metadata(path) {
        let id = meta.ino();
        inner.record(id, relpath(path));
    }

    /* Then walk children and recurse into directories. */
    let entries = match fs::read_dir(path) {
        Ok(e) => e,
        Err(e) => {
            debug!("readdir {} failed: {}", path.display(), e);
            return Ok(());
        }
    };
    for ent in entries.flatten() {
        let ft = match ent.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if !ft.is_dir() {
            continue;
        }
        let _ = add_watch_and_walk(inotify, inner, &ent.path());
    }
    Ok(())
}

impl Watcher {
    pub fn start(shutdown: Arc<AtomicBool>) -> Result<Self> {
        let mut inotify = Inotify::init().context("inotify_init")?;
        let inner = Arc::new(Mutex::new(Inner::new()));

        {
            let mut g = inner.lock().unwrap();
            add_watch_and_walk(&mut inotify, &mut g, Path::new(CGROUP_ROOT))?;
        }

        let inner_for_thread = inner.clone();
        let shutdown_for_thread = shutdown.clone();
        let thread = std::thread::Builder::new()
            .name("cgfd-inotify".into())
            .spawn(move || run_loop(inotify, inner_for_thread, shutdown_for_thread))
            .context("spawn inotify thread")?;

        Ok(Self {
            inner,
            shutdown,
            thread: Some(thread),
        })
    }

    /// Snapshot the current view of cgroups. Drains the deleted list.
    pub fn snapshot(&self) -> CgroupView {
        let mut g = self.inner.lock().unwrap();
        CgroupView {
            id_to_path: g.id_to_path.clone(),
            watches: g.wd_to_path.len(),
            deleted_ids: std::mem::take(&mut g.deleted),
        }
    }

    /// Resolve a single cgroup_id to a path (for unknown IDs in
    /// `cg_counts`, e.g., a cgroup that appeared between inotify
    /// events). Walks `/sys/fs/cgroup` once and caches.
    pub fn resolve_unknown(&self, id: u64) -> Option<PathBuf> {
        for entry in WalkDir::new(CGROUP_ROOT).into_iter().flatten() {
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            if !meta.is_dir() {
                continue;
            }
            if meta.ino() == id {
                let rel = relpath(entry.path());
                let mut g = self.inner.lock().unwrap();
                g.record(id, rel.clone());
                return Some(rel);
            }
        }
        None
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run_loop(mut inotify: Inotify, inner: Arc<Mutex<Inner>>, shutdown: Arc<AtomicBool>) {
    use std::os::unix::io::AsRawFd;
    let mut buffer = [0u8; 8192];
    let fd = inotify.as_raw_fd();
    while !shutdown.load(Ordering::Relaxed) {
        /*
         * Wait for inotify data with a short timeout so we periodically
         * re-check the shutdown flag. read_events_blocking() blocks
         * indefinitely and would hang Ctrl-C exit on idle systems.
         */
        let ready = unsafe {
            let mut read_fds: libc::fd_set = std::mem::zeroed();
            libc::FD_ZERO(&mut read_fds);
            libc::FD_SET(fd, &mut read_fds);
            let mut timeout = libc::timeval {
                tv_sec: 0,
                tv_usec: 100_000, /* 100ms */
            };
            libc::select(
                fd + 1,
                &mut read_fds,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut timeout,
            )
        };
        if ready <= 0 {
            continue;
        }
        let events = match inotify.read_events(&mut buffer) {
            Ok(it) => it,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) => {
                warn!("inotify read failed: {}", e);
                return;
            }
        };
        for event in events {
            handle_event(&mut inotify, &inner, event);
        }
    }
}

fn handle_event(inotify: &mut Inotify, inner: &Arc<Mutex<Inner>>, event: inotify::Event<&std::ffi::OsStr>) {
    let name = match event.name {
        Some(n) => n,
        None => return,
    };

    let parent = {
        let g = inner.lock().unwrap();
        match g.wd_to_path.get(&event.wd) {
            Some(p) => p.clone(),
            None => return,
        }
    };
    let path = parent.join(name);

    let mask = event.mask;
    if mask.contains(EventMask::CREATE) || mask.contains(EventMask::MOVED_TO) {
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(_) => return,
        };
        if !meta.is_dir() {
            return;
        }
        let mut g = inner.lock().unwrap();
        let _ = add_watch_and_walk(inotify, &mut g, &path);
    } else if mask.contains(EventMask::DELETE) || mask.contains(EventMask::MOVED_FROM) {
        let mut g = inner.lock().unwrap();
        if let Some(id) = g.forget_path(&relpath(&path)) {
            g.deleted.push(id);
        }
        /* Drop the watch if any */
        let wd_to_drop: Vec<WatchDescriptor> = g
            .wd_to_path
            .iter()
            .filter_map(|(wd, p)| if p == &path { Some(wd.clone()) } else { None })
            .collect();
        for wd in wd_to_drop {
            g.wd_to_path.remove(&wd);
        }
    }
}
