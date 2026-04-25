//! Snapshot data shipped from the collector to consumers (TUI, exporters).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::SystemTime;

/// One row per cgroup.
#[derive(Debug, Clone)]
pub struct CgroupRow {
    /// Path under `/sys/fs/cgroup` (without the prefix). For the root
    /// cgroup this is `""`.
    pub path: PathBuf,
    /// Kernfs inode number — same as `bpf_get_current_cgroup_id()`.
    pub id: u64,
    /// Display-clamped FD count (`max(0, raw)`).
    pub count: i64,
    /// Raw count from BPF, may be negative under transient drift.
    pub raw_count: i64,
    /// Percentage of `Snapshot::total_fds`.
    pub pct_of_total: f64,
    /// Last N counts (oldest first). At a 1 s tick this holds 30 min
    /// of history per cgroup (`HISTORY_LEN = 1800`). The TUI's table
    /// view aggregates the last 5 min into a sparkline; the detail
    /// view shows the full window via ratatui's Sparkline widget.
    pub history: VecDeque<i64>,
    /// `count - previous count` for the most recent tick.
    pub delta: i64,
}

/// Telemetry from the BPF stats array.
#[derive(Debug, Clone, Default)]
pub struct Health {
    /// 1 once the bootstrap iter has finished and hooks are in
    /// lock-free hot-path mode.
    pub iter_done: bool,
    /// Number of failed `fdtable_meta` inserts — raise `--fdtables-max`.
    pub meta_full: u64,
    /// Number of failed `cg_counts` inserts — raise `--cgroups-max`.
    pub cg_full: u64,
    /// Close events that fired with `fd_count <= 0` (or no meta).
    pub underflow: u64,
    /// `close_files` calls that found a negative `fd_count`.
    pub neg_at_teardown: u64,
    /// Cgroups whose displayed count was clamped from a negative raw
    /// value this tick.
    pub negative_cgroups_now: u64,
    /// put_files_struct hook entries.
    pub put_files: u64,
    /// put_files_struct calls with files->count==1 (last ref).
    pub put_files_lastref: u64,
    /// put_files_struct calls that successfully drained meta.
    pub put_files_drained: u64,
    /// dup_fd fexit fires.
    pub dup_fd: u64,
    /// Sum of fds counted at dup_fd (cumulative).
    pub dup_fd_walked: u64,
    /// cgroup_attach_task hook fires.
    pub migrations: u64,
}

/// Whole-system snapshot at a single tick.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub ts: SystemTime,
    pub rows: Vec<CgroupRow>,
    pub total_fds: i64,
    pub total_cgroups: usize,
    pub watched_cgroups: usize,
    pub inotify_watches: usize,
    pub health: Health,
}

impl Snapshot {
    pub fn empty() -> Self {
        Self {
            ts: SystemTime::now(),
            rows: vec![],
            total_fds: 0,
            total_cgroups: 0,
            watched_cgroups: 0,
            inotify_watches: 0,
            health: Health::default(),
        }
    }
}

/// Per-cgroup history ring used internally by the collector to derive
/// `CgroupRow::history` and `delta`.
pub(crate) struct History {
    pub history: VecDeque<i64>,
    pub last: i64,
}

impl History {
    pub fn new() -> Self {
        Self {
            history: VecDeque::with_capacity(HISTORY_LEN),
            last: 0,
        }
    }

    pub fn push(&mut self, v: i64) -> i64 {
        if self.history.len() == HISTORY_LEN {
            self.history.pop_front();
        }
        self.history.push_back(v);
        let delta = v - self.last;
        self.last = v;
        delta
    }
}

/// 1 hour at 1Hz tick. Detail view plots two charts: the most-recent
/// 5 min (`TABLE_SPARK_WINDOW`) and the full retention. ~28 KB per
/// cgroup at 8B/sample.
pub const HISTORY_LEN: usize = 3600;
/// Window the table view's compact sparkline AND the detail view's
/// short chart cover (most-recent 5 min).
pub const TABLE_SPARK_WINDOW: usize = 300;
