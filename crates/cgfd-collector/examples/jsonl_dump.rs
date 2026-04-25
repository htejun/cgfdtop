//! `cargo run --example jsonl_dump -p cgfd-collector --release`
//!
//! Streams collector snapshots to stdout, one JSON line per tick.
//! Run with `sudo` (BPF programs require CAP_BPF + CAP_SYS_ADMIN).

use std::io::Write;

use anyhow::Result;
use cgfd_collector::{CollectorBuilder, Snapshot};

fn main() -> Result<()> {
    env_logger::init();
    let handle = CollectorBuilder::new().build()?.start()?;
    let rx = handle.subscribe();
    let stdout = std::io::stdout();
    let mut w = stdout.lock();

    while let Ok(snap) = rx.recv() {
        write_snapshot(&mut w, &snap)?;
        w.flush()?;
    }
    Ok(())
}

fn write_snapshot<W: Write>(w: &mut W, s: &Snapshot) -> std::io::Result<()> {
    let ts = s
        .ts
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    write!(
        w,
        r#"{{"ts":{:.3},"total_fds":{},"total_cgroups":{},"watched":{},"watches":{},"health":{{"iter_done":{},"meta_full":{},"cg_full":{},"underflow":{},"neg_at_teardown":{},"negative_cgroups_now":{},"put_files":{},"put_files_lastref":{},"put_files_drained":{},"dup_fd":{},"dup_fd_walked":{},"migrations":{}}},"rows":["#,
        ts,
        s.total_fds,
        s.total_cgroups,
        s.watched_cgroups,
        s.inotify_watches,
        s.health.iter_done,
        s.health.meta_full,
        s.health.cg_full,
        s.health.underflow,
        s.health.neg_at_teardown,
        s.health.negative_cgroups_now,
        s.health.put_files,
        s.health.put_files_lastref,
        s.health.put_files_drained,
        s.health.dup_fd,
        s.health.dup_fd_walked,
        s.health.migrations,
    )?;
    let mut first = true;
    for row in &s.rows {
        if !first {
            write!(w, ",")?;
        }
        first = false;
        let path = row.path.display().to_string().replace('"', "\\\"");
        write!(
            w,
            r#"{{"id":{},"path":"{}","count":{},"raw":{},"pct":{:.2},"delta":{}}}"#,
            row.id, path, row.count, row.raw_count, row.pct_of_total, row.delta,
        )?;
    }
    writeln!(w, "]}}")?;
    Ok(())
}
