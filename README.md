# cgfdtop

Per-cgroup open file-descriptor count tracker, built on libbpf-rs +
ratatui. Two crates:

- **`cgfd-collector`** — embeddable library that loads the BPF program,
  watches cgroup creation/deletion via inotify, and publishes
  `Snapshot`s. No UI dependency.
- **`cgfdtop`** — TUI binary built on top of the library.

The design is documented in
`~/.claude/plans/write-a-libbpf-rs-based-zippy-peach.md`.

## Build

```sh
cargo build --release
```

Requirements: clang ≥ 16, libbpf development headers, and a kernel with
BTF + the standard fentry/fexit/raw_tp/bpf_iter task support
(≈ Linux 5.8+; `bpf_spin_lock` and `bpf_iter` task callback are the
features you need).

## Run

The collector loads BPF programs that hook `fd_install`,
`file_close_fd_locked`, `__put_unused_fd`, `dup_fd`, `close_files`,
and `cgroup_attach_task`, plus a one-shot `iter/task` for bootstrap.
That requires `CAP_BPF + CAP_SYS_ADMIN` — run as root or with the
appropriate capabilities.

```sh
sudo ./target/release/cgfdtop                  # TUI
sudo ./target/release/cgfdtop --no-tui -v      # JSONL stream
sudo ./target/release/examples/jsonl_dump      # library-only smoke test
```

### Keys

| key       | action                                                |
|-----------|-------------------------------------------------------|
| `1/2/3`   | switch view: top table / top-N bar chart / tree       |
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

## Verification

The plan lists nine end-to-end checks. Run them in order on a
non-production host:

1. `cargo build -p cgfd-collector && cargo build -p cgfdtop`.
2. `sudo target/release/examples/jsonl_dump | head -3` — see snapshots.
3. **FD churn**: in another terminal,
   `for i in $(seq 1 100); do sleep 1 < /dev/null & done` — under a
   `systemd-run --scope`. The scope's row should jump by ≈100.
4. **fork dup**:
   `bash -c 'exec 9</etc/passwd; (sleep 5)'` — both parent and child
   reflect fd 9.
5. **Cgroup churn**:
   `for i in $(seq 1 50); do systemd-run --scope -u "test-$i.scope" sleep 0.1; done`
   — new cgroups appear and are reaped.
6. **Migration**: in `systemd-run --scope -u src.scope bash`, do
   `echo $$ > /sys/fs/cgroup/dst.scope/cgroup.procs`.
7. **Empty cgroup at startup**:
   `systemd-run --scope -u empty.scope sleep 0` — appears at 0,
   disappears.
8. **Inotify limits**: `sysctl fs.inotify.max_user_watches=64` and run
   on a busy host — expect a clear error, no panic.
9. **Map full**: `--cgroups-max 4` on a busy host — Health turns red.

## Verified

Stress-tested in `virtme-ng` against host kernel 6.19. Six tests:
fd-churn, fork-storm (500 forks), cgroup-churn (100 mkdir/rmdir),
migration, empty-cgroup, and 10s combined stress (16k+ forks). Every
test reports steady-state delta ≤ 1 vs `/proc` ground truth, with
zero `meta_full` / `cg_full` / `underflow` / `neg_at_teardown` events.
See `results/SUMMARY.md` for full numbers. Five real bugs were
uncovered and fixed during stress testing — see the same file for
the postmortem on each.

## Known limitations

- `MAX_FD_WORDS=128` in the BPF program caps the bitmap walk at 8192
  fds per fd_table. Larger fd_tables (RLIMIT_NOFILE > 8192) under-count
  the tail; surface via `Health::neg_at_teardown`.
- `close_files` is a static kernel function. If your kernel inlined it,
  the kprobe attach fails and drift accumulates upward at process
  exit. Logged at startup.
- CLONE_FILES across cgroups (rare): the entire shared count is
  attributed to whichever cgroup migrated last. Per-fd ownership
  tracking would be needed to fix.
- cgroup-v1 is not supported.

## Layout

```
cgfdtop/
├── crates/
│   ├── cgfd-collector/         # library
│   │   ├── build.rs            # libbpf-cargo SkeletonBuilder
│   │   ├── examples/jsonl_dump.rs
│   │   └── src/
│   │       ├── bpf/
│   │       │   ├── main.bpf.c  # all BPF programs and maps
│   │       │   ├── intf.h
│   │       │   └── vmlinux.h
│   │       ├── bpf_skel.rs
│   │       ├── cgroups.rs      # inotify watcher
│   │       ├── collector.rs    # public API
│   │       ├── lib.rs
│   │       └── snapshot.rs
│   └── cgfdtop/                # TUI binary
│       └── src/
│           ├── main.rs
│           └── tui/{mod,app,widgets,theme}.rs
├── Cargo.toml                  # workspace
└── rust-toolchain.toml
```
