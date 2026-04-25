# cgfdtop

Per-cgroup open file-descriptor count tracker (BPF + ratatui).

![cgfdtop in action: table view, then Enter into the detail view with live FD-count charts](images/hero.gif)

<details>
<summary>Static screenshots (table view, detail view)</summary>

Table view — sorted by FDs, history column shows the recent
sparkline of each cgroup:

![main table view](images/table.png)

Detail view — two charts: the most-recent 5 min and the past hour,
both with `FDs` Y axis labeled with actual values:

![detail view with 5-min and 1-hour FD-count charts](images/detail.png)

</details>

> 🚨  **This is a proof of concept, not a production tool.** The
> current implementation attaches its hooks to *implementation
> details* of the kernel's FD machinery: `fentry/fd_install`,
> `fentry/file_close_fd_locked`, `fentry/do_close_on_exec`,
> `fexit/dup_fd`, `fentry/put_files_struct`, and **a kprobe on
> `put_files_struct.part.0`** — a symbol that only exists when GCC
> happens to do hot/cold splitting on that function. Across kernel
> versions, compiler versions, and `-O` levels, these hooks
> *silently* gain or lose coverage; small build changes can turn a
> stable observability tool into one that under-counts every
> process exit. **For this to be a reliable, distro-portable tool,
> the kernel needs four stable, documented `TRACE_EVENT`s on FD
> install / close / fd_table-alloc / fd_table-free.** See [The
> minimal kernel additions that would make this
> trivial](#the-minimal-kernel-additions-that-would-make-this-trivial)
> for the concrete proposal.

> ⚠️  **AI-generated code.** This entire repo — BPF program, Rust
> library, TUI, and tests — was written by Claude Code in an
> interactive session. It compiles and passes its own stress tests
> in `virtme-ng`, but it has **not been reviewed by a human**, has
> **not been deployed to production**, and almost certainly
> contains bugs that the iterative test loop didn't surface. Treat
> it as exploration, not as something to ship.

> 🛈  **Most of the BPF complexity here is bootstrap, not steady
> state.** The arena spinlock table, the fd_array walks, the
> `do_close_on_exec` hook, the `put_files_struct.part.0` kprobe —
> everything exists to reconstruct the current FD count of
> *fd_tables that already exist when the program loads*. **If you
> deploy cgfdtop early enough in system startup that no user-space
> cgroup is populated yet (e.g., from a systemd unit ordered before
> `basic.target`), the bootstrap walk is unnecessary and the BPF
> program collapses to ~30 lines of trivial hot-path code** — no
> iter, no arena, no spinlocks, no special-case hooks. The
> bootstrap exists only to retrofit onto an already-running system.
> See [Why it's hard](#why-its-hard) below for the full version of
> this argument.

Two crates:

- **`cgfd-collector`** — embeddable library that loads the BPF
  program, watches `/sys/fs/cgroup` with inotify, and publishes
  typed `Snapshot`s. No UI dependency.
- **`cgfdtop`** — ratatui TUI built on top of it.

```sh
cargo build --release
sudo target/release/cgfdtop                  # TUI
sudo target/release/cgfdtop --no-tui -v      # JSONL stream
sudo target/release/examples/jsonl_dump      # library-only smoke test
```

Verified inside virtme-ng against host kernel 6.19 and a separate
test VM running 7.0. Steady-state delta vs `/proc`-walked ground
truth stays within single digits across 16k+ FD events under
combined-stress workloads (`results/SUMMARY.md` has the full numbers
and the postmortem on bugs found during testing).


## Design

### What we track

- Per-cgroup-v2 count of open file descriptors.
- "FDs of tasks currently in this cgroup" — same semantic as `find
  /sys/fs/cgroup/<cg>/cgroup.procs | xargs -I{} ls /proc/{}/fd | wc -l`.
- Migrations move the count with the task.

### Why it's hard

Linux **does not keep** an FD count anywhere. `RLIMIT_NOFILE` is
applied to the *fd index* in `alloc_fd()` ("lowest free first"
allocator policy makes the index a *de facto* count limit); there's
no `nr_open` field in `files_struct`. The only way to know the count
of a live fd_table is to walk `fdt->fd[]` and count non-NULL entries
— which is what `/proc/<pid>/fd/` does internally.

So the tracker has to:

1. **Bootstrap** by walking every existing fd_table at startup.
2. **Maintain incrementally** on every install / close / fork-dup /
   teardown / cgroup-migration event.
3. **Synchronize the bootstrap walk with the runtime hooks** so that
   one doesn't double-count or miss events the other is reacting to.

> **The bootstrap accounts for most of the BPF complexity in this
> repo.** The bitmap / fd_array walk, the per-fd_table arena
> spinlock table, the pointer-to-scalar launder via arena memory,
> the iter→hook coordination, the `do_close_on_exec` and
> `put_files_struct.part.0` workarounds for tail-coverage of
> pre-existing fd_tables — all of it exists because we have to
> reconstruct the *current* state of fd_tables that already exist
> when the program loads.
>
> A practical "no bootstrap needed" deployment for a server or
> container host would be: kexec'd-into-systemd → systemd unit
> ordered before everything else (`Before=basic.target`,
> `DefaultDependencies=no`) → cgfdtop loads BPF → systemd brings up
> the rest of userspace. Anything started after that point is
> captured cleanly via `dup_fd` (hooked) at fork and `fd_install` /
> `close_fd` (hooked) per operation. The bootstrap walk is only
> needed when retrofitting onto an already-running system.

### Architecture

```
                       BPF program (kernel)
                       ─────────────────────
             ┌──── fentry/fd_install ─────────────┐
fork ────► fexit/dup_fd  ──┐     ┌──┐       ┌──── │
exec ────► fentry/do_close_on_exec  │       │     │   .─.
exit ────► fentry/put_files_struct  │       │     │  ( arena
       └─► kprobe/put_files_struct.part.0   │     │     spinlock
move ────► raw_tp/cgroup_attach_task        │     │      table )
close ───► fentry/file_close_fd_locked      │     │     (16384)
                                        ▼   ▼     ▼
                          fdtable_meta hash      cg_counts
                          (files* → {cgid,        per-cpu hash
                           fd_count})             (cgid → count)
                                ▲                    │
                                │ once at startup    │
                       SEC("iter/task") bootstrap    ▼
                                              userspace lib
                                              (cgfd-collector)
                                                     │
                                                Snapshot
                                                     │
                                              ratatui TUI / JSONL
```

The library:
- loads the BPF skeleton, `set_max_entries` from CLI flags,
- attaches all hooks **first**, then triggers the bootstrap iter
  via `prog.test_run()` — this ordering eliminates the iter→attach
  gap window,
- flips a global `iter_done` byte; from then on, every hook bypasses
  the arena spinlock and runs on a lock-free fast path,
- watches `/sys/fs/cgroup` with inotify (recursive
  `add-watch-then-readdir` pattern, same shape as cAdvisor and
  `scx_layered`),
- on a timer, sums each `cg_counts[cgid]` across CPUs and resolves
  cgroup-id → path, publishing a `Snapshot`.

### Sync model

There's no atomic snapshot of all `files_struct`s in the kernel, so
the iter has to walk live state while hooks are firing concurrently
on other CPUs. We use the `arena_spin_lock` from `~/os/scx`'s
support library (built on plain atomic cmpxchg ops; works in
tracing-program contexts where the verifier forbids `bpf_spin_lock`):

- `meta_locks[16384]` in arena memory; per-fd_table slot picked by
  `(files_ptr >> 6) & 0x3FFF`.
- During scan (`iter_done == 0`), every hook and the iter take the
  same hash slot's lock before mutating `meta`.
- After scan, `iter_done` flips, and hooks branch around the lock
  entirely — pure `__sync_fetch_and_add` on `meta.fd_count` and the
  per-cpu `cg_counts`.

The fundamental safety property: for one fd_table, all writes to its
`meta` (from hooks AND iter) are serialized through one arena lock.
While iter holds the lock, kernel-side `fd_install` / `close_fd` /
… are gated on the fentry trampoline waiting for our hook to return
— so the iter walks `fdt->fd[]` against a frozen kernel state.

### `/proc` semantics, not `open_fds` bits

The kernel sets the `open_fds` bit in `alloc_fd()` *before* the file
pointer is installed in `fd_install()` (the two are non-atomic
writes separated by file open + namespace lookup). `/proc/<pid>/fd/`
filters out these in-flight allocations by checking `fdt->fd[i] !=
NULL`. We do the same in `walk_open_fds()` — `bpf_loop` over
`fd_array[i]`, count when non-NULL. Without that filter the iter
would over-count concurrent open() calls and stay drifted by +1 per
in-flight allocation it walked past.


## Hooks audit

Every kernel path that mutates `fdt->fd[]` or `fdt->open_fds[]`,
and which one of our hooks catches it.

| kernel path | what it does | hook |
|-------------|--------------|------|
| `alloc_fd()` | sets `open_fds` bit; no file ptr yet (in-flight) | (no hook needed — iter filters via `fd_array != NULL`) |
| `fd_install()` | `rcu_assign_pointer(fdt->fd[fd], file)` | `fentry/fd_install` |
| `file_close_fd_locked()` | clears bit + NULLs `fd_array[fd]`, called by `close_fd`, `file_close_fd`, `__close_range` loop | `fentry/file_close_fd_locked` |
| `__put_unused_fd()` from alloc_fd error paths | clears bit, `fd_array[fd]` was NULL anyway | (no count change to track) |
| `do_close_on_exec()` | exec close-on-exec loop, calls `__put_unused_fd` + `filp_close` inline | `fentry/do_close_on_exec` (we walk `close_on_exec[]` and bulk-decrement) |
| `dup_fd()` | fork copies fd_table | `fexit/dup_fd` (walks new `fd_array` to compute count) |
| `close_files()` | inlined into `put_files_struct`, iterates fd_table at teardown | `kprobe/put_files_struct.part.0` (where GCC split it) **or** `fentry/put_files_struct` with `count==1` check |
| `cgroup_attach_task` tracepoint | task changes cgroup | `raw_tp/cgroup_attach_task` |
| `do_dup2()` (`dup2`/`dup3`/`replace_fd`) | inline `rcu_assign + __set_open_fd`, no `fd_install` | **NOT HOOKED** — small drift source, see "remaining holes" below |
| Bootstrap | walk every existing fd_table | `SEC("iter/task")` runs once at startup |


## The minimal kernel additions that would make this trivial

The complexity of this BPF program is largely a consequence of
having to *reverse-engineer* state-transition events from
implementation-detail surfaces — fentry on internal helpers,
kprobe on a GCC hot/cold split symbol, walking bitmaps to
reconstruct counts. With four small additions to the kernel's FD
machinery the whole probe surface would collapse to a handful of
trace events that fire at exactly the right moments.

### 1. `trace_fd_install(files_struct *files, unsigned fd, struct file *file)`

Fired in `fd_install()` *after* `rcu_assign_pointer(fdt->fd[fd],
file)` (so the kernel state is already settled when we observe the
event — no in-flight window).

Replaces our `fentry/fd_install` and `fexit/do_dup2` — covers the
last hole today, since `do_dup2` would also use this trace point at
its `rcu_assign_pointer` site.

### 2. `trace_fd_close(files_struct *files, unsigned fd)`

Fired after the bit-clear / file-pointer-NULLing in
`__put_unused_fd()` and the `do_close_on_exec()` loop. Same event,
two callers.

Replaces our `fentry/file_close_fd_locked` AND
`fentry/do_close_on_exec`. (Today we have to hook both because
exec's CLOEXEC path bypasses the close_fd helper.)

### 3. `trace_files_struct_alloc(files_struct *oldf, files_struct *newf, unsigned nr_inherited)`

Fired at the end of `dup_fd()` (and any other path that allocates a
new `files_struct` by copy). The third arg is the count copied from
the parent — saves the BPF program from having to walk `open_fds[]`
itself at the alloc point.

Replaces our `fexit/dup_fd` *and* the `walk_open_fds()` helper at
fork time.

### 4. `trace_files_struct_free(files_struct *files, unsigned nr_remaining)`

Fired in the `close_files()` path (today inlined into
`put_files_struct` and not separately accessible without the GCC
hot/cold split kludge), with the count of FDs still installed at
free time.

Replaces our `kprobe/put_files_struct.part.0` + the
`fentry/put_files_struct` ref-count check, and works on every
toolchain regardless of inlining choices.

### Why this set is the minimum

- **Why not just one "fd count delta" event?** Because per-cgroup
  attribution requires knowing *which* `files_struct` the fd
  belongs to (CLONE_FILES sharing means it's not always
  `current->files`). The events have to carry the `files_struct *`.
- **Why include allocation/free events?** Because without them, the
  tracker has no way to attach state to a new fd_table or know when
  it's safe to clean up.
- **Why is `cgroup_attach_task` not in the list?** It already
  exists (`include/trace/events/cgroup.h`) and we use it via
  `raw_tp/cgroup_attach_task`. It's the one piece of the puzzle the
  kernel already exposes cleanly.

With those four trace events, the entire BPF program collapses to
~50 lines of trivially-verifiable hot-path code — no
arena-spinlock coordination, no bitmap walks, no GCC-split kludges,
no in-flight-bit filtering.


## Accuracy and remaining holes

### What is accurate

- **Steady state on stable workloads** — install/close on existing
  tasks, in a single cgroup. `delta = 0` on these tests.
- **Migrations** — count moves exactly with `cgroup_attach_task`.
- **Empty cgroups at startup** — discovered via inotify, lazily
  populated when first activity hits.
- **Cgroup churn** (mkdir / rmdir cycles) — perfect with no leaks.
- **Process exit / fd_table teardown** — cleanly drains, both with
  and without GCC's hot/cold split (kprobe on `.part.0` is
  attempted, falls through to `fentry/put_files_struct` if the
  symbol doesn't exist).

### Remaining holes (in approximate order of contribution)

1. **`arena_spin_lock` retry-budget timeouts under extreme
   contention.** When ~16 install/close events land on the same
   hashed lock slot during the iter walk, the lock's bounded
   `cond_break` retry exhausts and returns `-ETIMEDOUT`. The hook
   falls back to a lock-free atomic op, but at that moment the iter
   may walk the same fd_array entry the kernel just `rcu_assign`-ed
   — counting the install once in the hook and once in the iter
   walk. Empirically observed at ~0.1% of events under 16k+ event
   stress workloads. The spinlock budget can't be raised without
   the verifier reasoning about unbounded loops.

2. **`do_dup2` (called from `dup3`/`dup2`/`replace_fd`) for a
   previously-closed target fd.** The kernel does
   `rcu_assign_pointer(fdt->fd[fd], file)` and `__set_open_fd(fd,
   …)` inline, bypassing both `fd_install` and
   `file_close_fd_locked`. Each such call to a previously-unopened
   target adds +1 drift. Common in shell pipe setup. Fix: add a
   `kprobe/do_dup2` and check whether the target fd was previously
   open before counting.

3. **CLONE_FILES across cgroups.** A shared `files_struct` is
   attributed to one cgroup at a time; if process A in cgroup X
   shares the table with process B in cgroup Y, the entire count
   moves to whichever cgroup's task most recently fired an event.
   Truly fixing this requires per-task fd-install contribution
   tracking (BPF_MAP_TYPE_TASK_STORAGE) and is out of scope for the
   current implementation.

4. **`MAX_FDS_WALK = 1024` cap on the per-fd_table walk.**
   fd_tables larger than 1024 fds under-count the tail at iter time
   and at `dup_fd` time. Default `RLIMIT_NOFILE` on most distros is
   1024 so this is fine for typical workloads; busy servers / DB
   workloads with raised rlimits would notice. Bumping the cap is
   straightforward but trades verifier-state budget for coverage.

5. **Inherent iter-walk vs. kernel-rcu-assign race.** Even with the
   arena spinlock perfectly held, an install via `do_dup2` (hole
   #2) is invisible to the lock and can land in `fd_array[]` while
   iter walks past the same index. The kernel's `file_lock` is the
   only thing that fences this — it's a sleepable kernel spinlock
   that BPF programs can't acquire.

### Health telemetry

Every `Snapshot` carries a `Health` struct with the following
counters; they're surfaced in the TUI header and via JSONL. Look at
these to understand any drift you're seeing:

- `iter_done` — bootstrap finished.
- `meta_full` — `fdtable_meta` map is full; raise `--fdtables-max`.
- `cg_full` — `cg_counts` map is full; raise `--cgroups-max`.
- `underflow` — close events with `meta.fd_count <= 0` (lock
  fallback miss + #2 above).
- `neg_at_teardown` — `put_files_struct` saw a negative
  `fd_count`; we clamp to 0 at teardown.
- `dup_fd`, `dup_fd_walked` — fork dup events and total inherited
  fds counted at fork time.
- `put_files`, `put_files_lastref`, `put_files_drained` — teardown
  observability (the first counts every put, the third counts
  successful meta drains).
- `migrations` — `cgroup_attach_task` events.

In a healthy run, `dup_fd ≈ put_files_drained` and `underflow /
dup_fd ≪ 1%`.


## Run

The collector loads BPF programs that hook FD lifecycle paths, plus
a bootstrap `iter/task`. That requires `CAP_BPF + CAP_SYS_ADMIN` —
run as root or with the appropriate capabilities.

```sh
sudo target/release/cgfdtop                    # TUI
sudo target/release/cgfdtop --no-tui -v        # JSONL to stdout
sudo target/release/examples/jsonl_dump        # library smoke test
```

### TUI keys

| key       | action                                                |
|-----------|-------------------------------------------------------|
| `1/2/3`   | switch view: top table / top-N bar / tree             |
| `f/d/n`   | sort by FDs / Δ/s / name                              |
| `↑/↓`     | move selection                                        |
| `Enter`   | open detail pane for selected cgroup                  |
| `Esc`     | close detail pane                                     |
| `+ / -`   | grow / shrink top-N in bar view                       |
| `q`       | quit                                                  |

### CLI

```
cgfdtop [OPTIONS]

  --cgroups-max <N>     BPF cg_counts max entries          [1024]
  --fdtables-max <N>    BPF fdtable_meta max entries       [65536]
  --tick-ms <N>         aggregation tick                   [1000]
  --top-n <N>           bar view top-N                     [20]
  --no-tui              stream JSONL snapshots to stdout
  -v / -vv              log level (warn / info / debug)
```

### Kernel requirements

- BTF (`/sys/kernel/btf/vmlinux`).
- `bpf_loop`, `bpf_arena_alloc_pages`, `BPF_MAP_TYPE_ARENA` —
  Linux 6.10+.
- `bpf_iter` task callback.
- The fentry attach points: `fd_install`, `file_close_fd_locked`,
  `do_close_on_exec`, `dup_fd`, `put_files_struct`. All in
  mainline since well before 5.10.
- `kprobe/put_files_struct.part.0` is best-effort — the collector
  silently skips it if the symbol is absent (kernels without GCC
  hot/cold split).


## Repo layout

```
~/os/cgfdtop/
├── Cargo.toml             # workspace
├── crates/
│   ├── cgfd-collector/    # library (BPF + inotify + Snapshot)
│   │   ├── build.rs
│   │   ├── examples/jsonl_dump.rs
│   │   └── src/
│   │       ├── bpf/{main.bpf.c,intf.h,vmlinux.h,bpf_arena_*.h,bpf_atomic.h,bpf_experimental.h}
│   │       ├── bpf_skel.rs
│   │       ├── cgroups.rs
│   │       ├── collector.rs
│   │       ├── snapshot.rs
│   │       └── lib.rs
│   └── cgfdtop/           # TUI binary
│       └── src/
│           ├── main.rs
│           └── tui/{mod,app,widgets,theme}.rs
├── results/
│   └── SUMMARY.md         # vng stress test results & bug postmortem
├── test/                  # vng + on-VM stress test scripts
└── README.md
```
