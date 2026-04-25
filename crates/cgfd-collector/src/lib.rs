//! Per-cgroup open-FD count collector.
//!
//! Embed [`Collector`] in your program to get a stream of [`Snapshot`]s
//! describing how many open file descriptors each cgroup-v2 cgroup
//! holds. The collector loads a BPF program that hooks fd_install,
//! close_fd, dup_fd, close_files, and cgroup_attach_task; primes the
//! initial state via a BPF task iterator; and watches `/sys/fs/cgroup`
//! with inotify for cgroup creation/deletion.
//!
//! ```no_run
//! use cgfd_collector::CollectorBuilder;
//! use std::time::Duration;
//!
//! let handle = CollectorBuilder::new()
//!     .tick(Duration::from_secs(1))
//!     .build()
//!     .unwrap()
//!     .start()
//!     .unwrap();
//! let snap = handle.current();
//! println!("{} cgroups, {} fds", snap.rows.len(), snap.total_fds);
//! ```

mod bpf_skel;

/// Indices into the `stats` BPF percpu array. Mirrors `enum cgfd_stat_idx`
/// in `src/bpf/intf.h` — keep these in sync if the C header changes.
#[allow(dead_code)]
pub(crate) mod bpf_intf {
    pub const CGFD_IDX_ITER_DONE: u32 = 0;
    pub const CGFD_IDX_META_FULL: u32 = 1;
    pub const CGFD_IDX_CG_FULL: u32 = 2;
    pub const CGFD_IDX_UNDERFLOW: u32 = 3;
    pub const CGFD_IDX_NEG_AT_TEARDOWN: u32 = 4;
    pub const CGFD_IDX_PUT_FILES: u32 = 5;
    pub const CGFD_IDX_PUT_FILES_LASTREF: u32 = 6;
    pub const CGFD_IDX_PUT_FILES_DRAINED: u32 = 7;
    pub const CGFD_IDX_DUP_FD: u32 = 8;
    pub const CGFD_IDX_DUP_FD_WALKED: u32 = 9;
    pub const CGFD_IDX_MIGRATIONS: u32 = 10;
    pub const CGFD_NR_STATS: u32 = 11;
}

pub mod cgroups;
pub mod collector;
pub mod snapshot;

pub use collector::{Collector, CollectorBuilder, CollectorHandle};
pub use snapshot::{CgroupRow, Health, Snapshot, HISTORY_LEN, TABLE_SPARK_WINDOW};
