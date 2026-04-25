//! Public Collector API.

use std::collections::HashMap;
use std::mem::MaybeUninit;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, Context, Result};
use crossbeam_channel::{bounded, Receiver, Sender};
use libbpf_rs::skel::{OpenSkel, Skel, SkelBuilder};
use libbpf_rs::MapCore;
use libbpf_rs::PrintLevel;
use log::{debug, info, warn};

use crate::bpf_intf::*;
use crate::bpf_skel::{MainSkel, MainSkelBuilder};
use crate::cgroups::Watcher;
use crate::snapshot::{CgroupRow, Health, History, Snapshot, HISTORY_LEN};

const DEFAULT_CGROUPS_MAX: u32 = 1024;
const DEFAULT_FDTABLES_MAX: u32 = 65536;
const DEFAULT_TICK: Duration = Duration::from_secs(1);

/// Builder for [`Collector`].
pub struct CollectorBuilder {
    cgroups_max: u32,
    fdtables_max: u32,
    tick: Duration,
}

impl Default for CollectorBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl CollectorBuilder {
    pub fn new() -> Self {
        Self {
            cgroups_max: DEFAULT_CGROUPS_MAX,
            fdtables_max: DEFAULT_FDTABLES_MAX,
            tick: DEFAULT_TICK,
        }
    }

    pub fn cgroups_max(mut self, n: u32) -> Self {
        self.cgroups_max = n;
        self
    }
    pub fn fdtables_max(mut self, n: u32) -> Self {
        self.fdtables_max = n;
        self
    }
    pub fn tick(mut self, d: Duration) -> Self {
        self.tick = d;
        self
    }

    pub fn build(self) -> Result<Collector> {
        Collector::open(self)
    }
}

/// Holds the loaded BPF skeleton and configuration; not yet running.
pub struct Collector {
    open_object: Box<MaybeUninit<libbpf_rs::OpenObject>>,
    builder: CollectorBuilder,
}

impl Collector {
    fn open(builder: CollectorBuilder) -> Result<Self> {
        Ok(Self {
            open_object: Box::new(MaybeUninit::uninit()),
            builder,
        })
    }

    /// Attach hooks, prime the maps via the bootstrap iter, and start
    /// the inotify and aggregation threads.
    pub fn start(self) -> Result<CollectorHandle> {
        /*
         * Route libbpf's own logging through the `log` crate instead
         * of having it spam stderr. The `kprobe put_files_struct.part.0`
         * not-found warning is the most common one, expected on
         * kernels without GCC hot/cold split, and would otherwise
         * splatter the TUI on those kernels.
         */
        libbpf_rs::set_print(Some((PrintLevel::Debug, |level, msg| {
            let line = msg.trim_end();
            match level {
                PrintLevel::Debug => log::debug!("libbpf: {}", line),
                PrintLevel::Info => log::info!("libbpf: {}", line),
                PrintLevel::Warn => log::debug!("libbpf: {}", line),
            }
        })));

        // The skeleton holds a borrow of `open_object` for its lifetime,
        // so we keep `open_object` boxed and stash it next to the skel.
        let mut open_object = self.open_object;
        let oo_ptr: *mut MaybeUninit<libbpf_rs::OpenObject> = &mut *open_object;
        // SAFETY: `open_object` outlives `skel` because both are moved
        // into the collector thread together below.
        let oo_ref = unsafe { &mut *oo_ptr };

        let skel_builder = MainSkelBuilder::default();
        let mut open_skel = skel_builder
            .open(oo_ref)
            .context("open BPF skeleton")?;

        open_skel
            .maps
            .fdtable_meta
            .set_max_entries(self.builder.fdtables_max)
            .context("set_max_entries fdtable_meta")?;
        open_skel
            .maps
            .cg_counts
            .set_max_entries(self.builder.cgroups_max)
            .context("set_max_entries cg_counts")?;

        let mut skel = open_skel.load().context("load BPF skeleton")?;

        /*
         * Hooks-first ordering. While iter_done==0 every hook (and the
         * iter itself) coordinates per-fd_table via the arena lock
         * table. Once iter completes, we flip iter_done so hooks
         * bypass the lock and run on the lock-free fast path.
         *
         * The kprobe on `put_files_struct.part.0` is optional — kernels
         * that didn't get the GCC hot/cold split don't have that
         * symbol. The fentry on `put_files_struct` covers the cleanup
         * on those kernels, so we silently skip the kprobe if attach
         * fails.
         */
        attach_with_optional_kprobe(&mut skel).context("attach BPF skeleton")?;
        run_bootstrap_iter(&mut skel).context("bootstrap iter")?;
        set_stat(&skel, CGFD_IDX_ITER_DONE, 1).context("set iter_done")?;

        info!("cgfd-collector: hooks attached, bootstrap iter complete");

        let shutdown = Arc::new(AtomicBool::new(false));
        let watcher = Watcher::start(shutdown.clone()).context("start cgroup watcher")?;

        let snapshot = Arc::new(RwLock::new(Snapshot::empty()));
        let (sender, _hold_receiver) = bounded::<Snapshot>(64);
        let subscribers: Arc<RwLock<Vec<Sender<Snapshot>>>> =
            Arc::new(RwLock::new(vec![sender]));

        let tick = self.builder.tick;
        let snapshot_for_thread = snapshot.clone();
        let subscribers_for_thread = subscribers.clone();
        let shutdown_for_thread = shutdown.clone();
        let watcher_arc = Arc::new(watcher);
        let watcher_for_thread = watcher_arc.clone();

        let thread = std::thread::Builder::new()
            .name("cgfd-aggregator".into())
            .spawn(move || {
                let mut hist: HashMap<u64, History> = HashMap::new();
                while !shutdown_for_thread.load(Ordering::Relaxed) {
                    match build_snapshot(&skel, &watcher_for_thread, &mut hist) {
                        Ok(snap) => {
                            *snapshot_for_thread.write().unwrap() = snap.clone();
                            // broadcast to subscribers; drop any whose
                            // bounded queue is full and which the
                            // consumer abandoned.
                            let subs = subscribers_for_thread.read().unwrap();
                            for tx in subs.iter() {
                                let _ = tx.try_send(snap.clone());
                            }
                        }
                        Err(e) => {
                            warn!("snapshot build failed: {}", e);
                        }
                    }
                    std::thread::sleep(tick);
                }
            })
            .context("spawn aggregator thread")?;

        Ok(CollectorHandle {
            shutdown,
            thread: Some(thread),
            snapshot,
            subscribers,
            _watcher: watcher_arc,
            _open_object: open_object,
        })
    }
}

/// Handle to a running collector. Drop or call `shutdown()` to stop.
pub struct CollectorHandle {
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    snapshot: Arc<RwLock<Snapshot>>,
    subscribers: Arc<RwLock<Vec<Sender<Snapshot>>>>,
    _watcher: Arc<Watcher>,
    // Keep BPF object alive for the lifetime of the handle.
    _open_object: Box<MaybeUninit<libbpf_rs::OpenObject>>,
}

impl CollectorHandle {
    /// Read the most recent snapshot.
    pub fn current(&self) -> Snapshot {
        self.snapshot.read().unwrap().clone()
    }

    /// Subscribe to the snapshot stream. Each subscriber gets its own
    /// bounded(64) channel; send-failures are dropped silently.
    pub fn subscribe(&self) -> Receiver<Snapshot> {
        let (tx, rx) = bounded(64);
        self.subscribers.write().unwrap().push(tx);
        rx
    }

    pub fn shutdown(mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for CollectorHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn attach_with_optional_kprobe(skel: &mut MainSkel<'_>) -> Result<()> {
    use libbpf_rs::ProgramMut;
    /*
     * Mirror skel.attach() but tolerate the
     * `put_files_struct.part.0` kprobe failing to attach (kernel
     * may not have the GCC hot/cold split symbol).
     */
    let progs: Vec<ProgramMut<'_>> = skel.object_mut().progs_mut().collect();
    for prog in progs {
        let name = prog.name().to_string_lossy().to_string();
        match prog.attach() {
            Ok(link) => {
                std::mem::forget(link);
            }
            Err(e) => {
                if name.contains("put_files_struct_part") {
                    log::warn!(
                        "optional kprobe '{}' could not attach (likely \
                         no .part.0 symbol on this kernel): {} — \
                         continuing; fentry/put_files_struct still covers \
                         teardown on this build.",
                        name,
                        e
                    );
                    continue;
                }
                return Err(anyhow!("attach prog '{}' failed: {}", name, e));
            }
        }
    }
    Ok(())
}

fn run_bootstrap_iter(skel: &mut MainSkel<'_>) -> Result<()> {
    use libbpf_rs::Iter;
    use std::io::Read;

    let prog = &skel.progs.bootstrap_iter;
    let link = prog.attach().context("attach iter prog")?;
    let mut it = Iter::new(&link).context("Iter::new")?;
    // Drain the iter to drive every per-task callback.
    let mut buf = [0u8; 4096];
    loop {
        match it.read(&mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => return Err(anyhow!("iter read failed: {}", e)),
        }
    }
    Ok(())
}

fn set_stat(skel: &MainSkel<'_>, idx: u32, val: u64) -> Result<()> {
    let key = idx.to_ne_bytes();
    let nr_cpus = libbpf_rs::num_possible_cpus().context("num_possible_cpus")?;
    // The percpu array gets one slot per CPU; set every CPU's slot to
    // the same value so the OR-style read returns it regardless of CPU.
    let val_bytes = val.to_ne_bytes();
    let percpu: Vec<Vec<u8>> = (0..nr_cpus).map(|_| val_bytes.to_vec()).collect();
    skel.maps
        .stats
        .update_percpu(&key, &percpu, libbpf_rs::MapFlags::ANY)
        .with_context(|| format!("update stats[{}]", idx))?;
    Ok(())
}

fn read_stat_sum(skel: &MainSkel<'_>, idx: u32) -> Result<u64> {
    let key = idx.to_ne_bytes();
    let percpu = skel
        .maps
        .stats
        .lookup_percpu(&key, libbpf_rs::MapFlags::ANY)?
        .ok_or_else(|| anyhow!("stats[{}] missing", idx))?;
    let mut sum: u64 = 0;
    for v in percpu {
        let arr: [u8; 8] = v.as_slice().try_into().unwrap_or([0u8; 8]);
        sum = sum.wrapping_add(u64::from_ne_bytes(arr));
    }
    Ok(sum)
}

fn read_stat_any(skel: &MainSkel<'_>, idx: u32) -> Result<u64> {
    /* For ITER_DONE we set every CPU to the same value, so any will do. */
    let key = idx.to_ne_bytes();
    let percpu = skel
        .maps
        .stats
        .lookup_percpu(&key, libbpf_rs::MapFlags::ANY)?
        .ok_or_else(|| anyhow!("stats[{}] missing", idx))?;
    let arr: [u8; 8] = percpu
        .first()
        .map(|v| v.as_slice().try_into().unwrap_or([0u8; 8]))
        .unwrap_or([0u8; 8]);
    Ok(u64::from_ne_bytes(arr))
}

fn build_snapshot(
    skel: &MainSkel<'_>,
    watcher: &Arc<Watcher>,
    hist: &mut HashMap<u64, History>,
) -> Result<Snapshot> {
    let view = watcher.snapshot();

    // Reap deleted cgroup ids from the history map.
    for id in &view.deleted_ids {
        hist.remove(id);
    }

    // Iterate cg_counts.
    let mut rows_by_id: HashMap<u64, i64> = HashMap::new();
    for key in skel.maps.cg_counts.keys() {
        if key.len() != 8 {
            continue;
        }
        let id = u64::from_ne_bytes(key.as_slice().try_into().unwrap());
        let percpu = match skel
            .maps
            .cg_counts
            .lookup_percpu(&key, libbpf_rs::MapFlags::ANY)?
        {
            Some(v) => v,
            None => continue,
        };
        let mut sum: i64 = 0;
        for v in percpu {
            let arr: [u8; 8] = v.as_slice().try_into().unwrap_or([0u8; 8]);
            sum = sum.wrapping_add(i64::from_ne_bytes(arr));
        }
        rows_by_id.insert(id, sum);
    }

    // Build rows: union of cg_counts keys and inotify-discovered cgroup
    // ids so we always show every cgroup, including empty ones.
    let mut all_ids: HashMap<u64, PathBuf> = view.id_to_path.clone();
    for &id in rows_by_id.keys() {
        if !all_ids.contains_key(&id) {
            // Try lazy resolve
            if let Some(p) = watcher.resolve_unknown(id) {
                all_ids.insert(id, p);
            } else {
                all_ids.insert(id, PathBuf::from(format!("?cgid={}", id)));
            }
        }
    }

    let mut rows = Vec::with_capacity(all_ids.len());
    let mut total_fds: i64 = 0;
    let mut neg_now: u64 = 0;
    for (id, path) in all_ids.into_iter() {
        let raw = *rows_by_id.get(&id).unwrap_or(&0);
        let display = raw.max(0);
        if raw < 0 {
            neg_now += 1;
        }
        total_fds = total_fds.saturating_add(display);

        let h = hist.entry(id).or_insert_with(History::new);
        let delta = h.push(display);

        rows.push(CgroupRow {
            path,
            id,
            count: display,
            raw_count: raw,
            pct_of_total: 0.0,
            history: h.history.clone(),
            delta,
        });
    }
    let total_for_pct = total_fds.max(1);
    for r in &mut rows {
        r.pct_of_total = (r.count as f64) / (total_for_pct as f64) * 100.0;
    }

    let _ = HISTORY_LEN; // silence unused-import on some configurations

    let health = Health {
        iter_done: read_stat_any(skel, CGFD_IDX_ITER_DONE)? != 0,
        meta_full: read_stat_sum(skel, CGFD_IDX_META_FULL)?,
        cg_full: read_stat_sum(skel, CGFD_IDX_CG_FULL)?,
        underflow: read_stat_sum(skel, CGFD_IDX_UNDERFLOW)?,
        neg_at_teardown: read_stat_sum(skel, CGFD_IDX_NEG_AT_TEARDOWN)?,
        negative_cgroups_now: neg_now,
        put_files: read_stat_sum(skel, CGFD_IDX_PUT_FILES)?,
        put_files_lastref: read_stat_sum(skel, CGFD_IDX_PUT_FILES_LASTREF)?,
        put_files_drained: read_stat_sum(skel, CGFD_IDX_PUT_FILES_DRAINED)?,
        dup_fd: read_stat_sum(skel, CGFD_IDX_DUP_FD)?,
        dup_fd_walked: read_stat_sum(skel, CGFD_IDX_DUP_FD_WALKED)?,
        migrations: read_stat_sum(skel, CGFD_IDX_MIGRATIONS)?,
    };

    let total_cgroups = rows.len();
    debug!(
        "snapshot: {} cgroups, {} fds total, health={:?}",
        total_cgroups, total_fds, health
    );

    Ok(Snapshot {
        ts: SystemTime::now(),
        rows,
        total_fds,
        total_cgroups,
        watched_cgroups: view.id_to_path.len(),
        inotify_watches: view.watches,
        health,
    })
}
