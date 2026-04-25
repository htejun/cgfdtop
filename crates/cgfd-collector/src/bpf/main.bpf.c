/* SPDX-License-Identifier: GPL-2.0 */
/*
 * cgfd-collector BPF program: per-cgroup open-FD count tracking.
 *
 * Sync model: hooks are attached BEFORE the bootstrap iter runs.
 * During scan (iter_done == 0) hooks coordinate with iter through a
 * fixed-size table of MCS-style "arena" spinlocks (sched_ext lib's
 * `arena_spin_lock`). The lock index for an fd_table is
 * `(files_ptr >> 6) & (NR_LOCKS - 1)` — multiple fd_tables share a lock
 * slot via hashing, but `NR_LOCKS = 4096` keeps collisions rare. After
 * iter completes and `iter_done` flips to 1, every hook bypasses the
 * lock and falls through to lock-free atomic ops; the lock table is
 * effectively dead memory thereafter.
 *
 * The kernel verifier forbids `bpf_spin_lock` in tracing programs, so
 * we use the arena qspinlock implementation from the sched_ext support
 * library, which is built on top of plain `atomic_*` cmpxchg ops and
 * works in fentry / kprobe / iter contexts.
 */

#define BPF_NO_KFUNC_PROTOTYPES
#include "vmlinux.h"
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>
#include <bpf/bpf_core_read.h>

/* Arena + arena spinlock infrastructure (vendored from scx). */
#include "bpf_arena_common.bpf.h"
#include "bpf_atomic.h"
#include "bpf_arena_spin_lock.h"

#include "intf.h"

char LICENSE[] SEC("license") = "GPL";

#define EEXIST 17
#define MAX_CAS_RETRIES 8
/* Cap on FD walk extent. 1024 covers default RLIMIT_NOFILE on most
 * distros. Larger fd_tables under-count the tail (rare in practice).
 */
#define MAX_FDS_WALK 1024
#define NR_LOCKS 16384
#define LOCK_MASK (NR_LOCKS - 1)
#define NR_LAUNDER_SLOTS 64
#define LAUNDER_MASK (NR_LAUNDER_SLOTS - 1)

struct fdtable_meta {
	__u64 cgroup_id;
	__s32 fd_count;
};

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__type(key, __u64);
	__type(value, struct fdtable_meta);
	__uint(max_entries, 1);
} fdtable_meta SEC(".maps");

struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_HASH);
	__type(key, __u64);
	__type(value, __s64);
	__uint(max_entries, 1);
} cg_counts SEC(".maps");

struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__type(key, __u32);
	__type(value, __u64);
	__uint(max_entries, CGFD_NR_STATS);
} stats SEC(".maps");

/*
 * Arena map. Required for arena_spin_lock_slowpath's per-CPU MCS qnodes
 * (declared with __arena in bpf_arena_spin_lock.h) and for our lock
 * table below.
 */
struct {
	__uint(type, BPF_MAP_TYPE_ARENA);
	__uint(map_flags, BPF_F_MMAPABLE);
#if defined(__TARGET_ARCH_arm64) || defined(__aarch64__)
	__uint(max_entries, 1 << 16);
	__ulong(map_extra, (1ull << 32));
#else
	__uint(max_entries, 1 << 20);
	__ulong(map_extra, (1ull << 44));
#endif
} arena SEC(".maps");

/*
 * 16384-entry arena spinlock table. Hooks and iter pick a slot via
 *   (files_ptr >> 6) & LOCK_MASK
 * after laundering the pointer through `ptr_to_scalar` below. After
 * iter completes (iter_done==1) hooks bypass these locks entirely and
 * run on the lock-free fast path.
 */
arena_spinlock_t __arena_global meta_locks[NR_LOCKS];

/*
 * Per-CPU arena scratch slots used to convert a tracked pointer into a
 * verifier-recognized scalar. `(__u64)ptr` does not strip the
 * PTR_TO_BTF_ID tag from the resulting register, and clang collapses
 * `volatile` / `barrier_var` / hash-map round-trip tricks back into a
 * direct shift on the pointer register. `bpf_probe_read_kernel` from
 * the arena slot's kernel-addressable address gives us a clean scalar.
 */
__u64 __arena_global launder_slots[NR_LAUNDER_SLOTS];

/*
 * Convert a tracked pointer into a scalar. Write to a per-CPU arena
 * slot, then bpf_probe_read_kernel the slot back into a stack u64 —
 * the read produces a scalar register the verifier permits shifting.
 */
static __always_inline __u64 ptr_to_scalar(void *ptr)
{
	__u32 cpu = bpf_get_smp_processor_id() & LAUNDER_MASK;
	__u64 __arena *slot = &launder_slots[cpu];
	*slot = (__u64)ptr;
	__u64 raw = 0;
	bpf_probe_read_kernel(&raw, sizeof(raw), (const void *)slot);
	return raw;
}

static __always_inline arena_spinlock_t __arena *meta_lock_for(struct files_struct *files)
{
	__u64 raw = ptr_to_scalar(files);
	__u64 idx = (raw >> 6) & LOCK_MASK;
	return &meta_locks[idx];
}

static __always_inline void stat_bump(__u32 idx)
{
	__u64 *p = bpf_map_lookup_elem(&stats, &idx);
	if (p)
		(*p)++;
}

static __always_inline void stat_set(__u32 idx, __u64 v)
{
	__u64 *p = bpf_map_lookup_elem(&stats, &idx);
	if (p)
		*p = v;
}

static __always_inline __u64 read_iter_done(void)
{
	__u32 idx = CGFD_IDX_ITER_DONE;
	__u64 *p = bpf_map_lookup_elem(&stats, &idx);
	return p ? *p : 0;
}

static __always_inline __u64 cgid_of_task(struct task_struct *task)
{
	struct cgroup *cg = BPF_CORE_READ(task, cgroups, dfl_cgrp);
	return cg ? BPF_CORE_READ(cg, kn, id) : 0;
}

static __always_inline struct fdtable_meta *
get_or_create_meta(struct files_struct *files, __u64 default_cg)
{
	__u64 key = (__u64)files;
	struct fdtable_meta *m;

	m = bpf_map_lookup_elem(&fdtable_meta, &key);
	if (m)
		return m;

	struct fdtable_meta init = {};
	init.cgroup_id = default_cg;
	init.fd_count = 0;
	int ret = bpf_map_update_elem(&fdtable_meta, &key, &init, BPF_NOEXIST);
	if (ret && ret != -EEXIST) {
		stat_bump(CGFD_IDX_META_FULL);
		return NULL;
	}
	return bpf_map_lookup_elem(&fdtable_meta, &key);
}

static __always_inline void cg_counts_add(__u64 cg, __s64 delta)
{
	__s64 *p = bpf_map_lookup_elem(&cg_counts, &cg);
	if (!p) {
		__s64 zero = 0;
		int ret = bpf_map_update_elem(&cg_counts, &cg, &zero,
					      BPF_NOEXIST);
		if (ret && ret != -EEXIST) {
			stat_bump(CGFD_IDX_CG_FULL);
			return;
		}
		p = bpf_map_lookup_elem(&cg_counts, &cg);
		if (!p)
			return;
	}
	__sync_fetch_and_add(p, delta);
}

/*
 * Atomic decrement-with-floor-at-0 used in the lock-free hot path.
 * Returns 1 on success, 0 if the counter was already at 0.
 */
static __always_inline int meta_dec_floor(struct fdtable_meta *m)
{
	__s32 cur = m->fd_count;

#pragma unroll
	for (int i = 0; i < MAX_CAS_RETRIES; i++) {
		if (cur <= 0)
			return 0;
		__s32 prev = __sync_val_compare_and_swap(&m->fd_count,
							 cur, cur - 1);
		if (prev == cur)
			return 1;
		cur = prev;
	}
	return 0;
}

/* ----- bitmap walks (used by iter and dup_fd / close_on_exec) ----- */

/*
 * Count installed FDs in `fdt`. Mirrors /proc/<pid>/fd/ semantics:
 *
 * The kernel sets a bit in `open_fds` during `alloc_fd()` BEFORE the
 * file pointer is installed via `fd_install()`. /proc reads
 * `fdt->fd[i]` and skips NULL entries, so it never counts an
 * "in-flight" allocation. We do the same: probe-read `fd_array[i]` for
 * every i and count only when non-NULL.
 *
 * Using `bpf_loop` keeps the verifier's state count bounded — the
 * callback is verified once. A naive unrolled loop blows past the 1M
 * insn / state-explosion limit at MAX_FDS_WALK=1024.
 */
struct walk_ctx {
	struct file **fd_array;
	__u32 max_fds;
	__s32 walked;
};

static int walk_one_fd(__u32 i, void *ctx_)
{
	struct walk_ctx *ctx = ctx_;
	if (i >= ctx->max_fds)
		return 1;	/* stop */
	struct file *fp = NULL;
	bpf_probe_read_kernel(&fp, sizeof(fp), &ctx->fd_array[i]);
	if (fp)
		ctx->walked++;
	return 0;
}

static __always_inline __s32 walk_open_fds(struct fdtable *fdt)
{
	struct walk_ctx ctx;
	ctx.max_fds = BPF_CORE_READ(fdt, max_fds);
	ctx.fd_array = BPF_CORE_READ(fdt, fd);
	ctx.walked = 0;

	if (!ctx.fd_array)
		return 0;
	if (ctx.max_fds > MAX_FDS_WALK)
		ctx.max_fds = MAX_FDS_WALK;

	bpf_loop(MAX_FDS_WALK, walk_one_fd, &ctx, 0);
	return ctx.walked;
}

struct cnt_ctx {
	unsigned long *bm;
	__u32 nwords;
	__s32 cnt;
};

static int cnt_one_word(__u32 i, void *ctx_)
{
	struct cnt_ctx *ctx = ctx_;
	if (i >= ctx->nwords)
		return 1;
	unsigned long word = 0;
	bpf_probe_read_kernel(&word, sizeof(word), &ctx->bm[i]);
	ctx->cnt += __builtin_popcountl(word);
	return 0;
}

static __always_inline __s32 count_close_on_exec(struct fdtable *fdt)
{
	struct cnt_ctx ctx;
	__u32 max_fds = BPF_CORE_READ(fdt, max_fds);
	ctx.bm = BPF_CORE_READ(fdt, close_on_exec);
	ctx.nwords = (max_fds + 63) / 64;
	ctx.cnt = 0;

	if (!ctx.bm)
		return 0;
	if (ctx.nwords > MAX_FDS_WALK / 64)
		ctx.nwords = MAX_FDS_WALK / 64;

	bpf_loop(MAX_FDS_WALK / 64, cnt_one_word, &ctx, 0);
	return ctx.cnt;
}

/* ----- runtime hooks ----- */

SEC("fentry/fd_install")
int BPF_PROG(fentry_fd_install, unsigned int fd, struct file *file)
{
	struct task_struct *task = bpf_get_current_task_btf();
	struct files_struct *files = BPF_CORE_READ(task, files);
	if (!files)
		return 0;

	__u64 cgid_now = cgid_of_task(task);
	struct fdtable_meta *m = get_or_create_meta(files, cgid_now);
	if (!m)
		return 0;

	__u64 cg;
	if (read_iter_done()) {
		__sync_fetch_and_add(&m->fd_count, 1);
		cg = m->cgroup_id;
	} else {
		arena_spinlock_t __arena *lk = meta_lock_for(files);
		if (arena_spin_lock(lk)) {
			/*
			 * Lock retry exhausted (rare, only under extreme
			 * contention). Don't drop the event — fall back
			 * to the lock-free atomic op.
			 */
			__sync_fetch_and_add(&m->fd_count, 1);
			cg = m->cgroup_id;
		} else {
			m->fd_count++;
			cg = m->cgroup_id;
			arena_spin_unlock(lk);
		}
	}
	cg_counts_add(cg, 1);
	return 0;
}

SEC("fentry/file_close_fd_locked")
int BPF_PROG(fentry_file_close_fd_locked, struct files_struct *files,
	     unsigned int fd)
{
	if (!files)
		return 0;
	__u64 key = (__u64)files;
	struct fdtable_meta *m = bpf_map_lookup_elem(&fdtable_meta, &key);
	if (!m) {
		stat_bump(CGFD_IDX_UNDERFLOW);
		return 0;
	}

	__u64 cg;
	if (read_iter_done()) {
		if (!meta_dec_floor(m)) {
			stat_bump(CGFD_IDX_UNDERFLOW);
			return 0;
		}
		cg = m->cgroup_id;
	} else {
		arena_spinlock_t __arena *lk = meta_lock_for(files);
		if (arena_spin_lock(lk)) {
			/* Lock retry exhausted; fall back to CAS-floor. */
			if (!meta_dec_floor(m)) {
				stat_bump(CGFD_IDX_UNDERFLOW);
				return 0;
			}
			cg = m->cgroup_id;
		} else {
			if (m->fd_count <= 0) {
				arena_spin_unlock(lk);
				stat_bump(CGFD_IDX_UNDERFLOW);
				return 0;
			}
			m->fd_count--;
			cg = m->cgroup_id;
			arena_spin_unlock(lk);
		}
	}
	cg_counts_add(cg, -1);
	return 0;
}

SEC("fentry/do_close_on_exec")
int BPF_PROG(fentry_do_close_on_exec, struct files_struct *files)
{
	if (!files)
		return 0;
	struct fdtable *fdt = BPF_CORE_READ(files, fdt);
	if (!fdt)
		return 0;

	__s32 to_close = count_close_on_exec(fdt);
	if (to_close <= 0)
		return 0;

	__u64 key = (__u64)files;
	struct fdtable_meta *m = bpf_map_lookup_elem(&fdtable_meta, &key);
	if (!m)
		return 0;

	__u64 cg;
	__s32 sub;

	if (read_iter_done()) {
		__s32 cur = m->fd_count;
		sub = cur >= to_close ? to_close : cur;
		if (sub <= 0) {
			stat_bump(CGFD_IDX_UNDERFLOW);
			return 0;
		}
		__sync_fetch_and_sub(&m->fd_count, sub);
		cg = m->cgroup_id;
	} else {
		arena_spinlock_t __arena *lk = meta_lock_for(files);
		if (arena_spin_lock(lk)) {
			/* Lock retry exhausted; fall back to atomic. */
			__s32 cur = m->fd_count;
			sub = cur >= to_close ? to_close : cur;
			if (sub <= 0) {
				stat_bump(CGFD_IDX_UNDERFLOW);
				return 0;
			}
			__sync_fetch_and_sub(&m->fd_count, sub);
			cg = m->cgroup_id;
		} else {
			__s32 cur = m->fd_count;
			sub = cur >= to_close ? to_close : cur;
			if (sub <= 0) {
				arena_spin_unlock(lk);
				stat_bump(CGFD_IDX_UNDERFLOW);
				return 0;
			}
			m->fd_count -= sub;
			cg = m->cgroup_id;
			arena_spin_unlock(lk);
		}
	}
	if (sub < to_close)
		stat_bump(CGFD_IDX_UNDERFLOW);
	cg_counts_add(cg, -(__s64)sub);
	return 0;
}

SEC("fexit/dup_fd")
int BPF_PROG(fexit_dup_fd, struct files_struct *oldf, struct fd_range *hole,
	     struct files_struct *newf)
{
	stat_bump(CGFD_IDX_DUP_FD);
	if (!newf || (unsigned long)newf >= (unsigned long)-4096)
		return 0;

	struct task_struct *task = bpf_get_current_task_btf();
	__u64 cgid = cgid_of_task(task);

	struct fdtable *fdt = BPF_CORE_READ(newf, fdt);
	if (!fdt)
		return 0;

	__s32 walked = walk_open_fds(fdt);

	__u64 key = (__u64)newf;
	struct fdtable_meta init = {};
	init.cgroup_id = cgid;
	init.fd_count = walked;
	int ret = bpf_map_update_elem(&fdtable_meta, &key, &init, BPF_NOEXIST);
	if (ret && ret != -EEXIST) {
		stat_bump(CGFD_IDX_META_FULL);
		return 0;
	}
	if (walked) {
		cg_counts_add(cgid, walked);
		__u32 idx = CGFD_IDX_DUP_FD_WALKED;
		__u64 *p = bpf_map_lookup_elem(&stats, &idx);
		if (p) *p += walked;
	}
	return 0;
}

static __always_inline void teardown_files(struct files_struct *files)
{
	if (!files)
		return;

	__u64 key = (__u64)files;
	struct fdtable_meta *m = bpf_map_lookup_elem(&fdtable_meta, &key);
	if (!m)
		return;
	stat_bump(CGFD_IDX_PUT_FILES_DRAINED);

	__s32 effective;
	__u64 cg;

	if (read_iter_done()) {
		effective = m->fd_count;
		cg = m->cgroup_id;
	} else {
		arena_spinlock_t __arena *lk = meta_lock_for(files);
		if (arena_spin_lock(lk)) {
			/* Lock retry exhausted; the read is still safe. */
			effective = m->fd_count;
			cg = m->cgroup_id;
		} else {
			effective = m->fd_count;
			cg = m->cgroup_id;
			arena_spin_unlock(lk);
		}
	}
	if (effective < 0) {
		stat_bump(CGFD_IDX_NEG_AT_TEARDOWN);
		effective = 0;
	}
	if (effective)
		cg_counts_add(cg, -(__s64)effective);
	bpf_map_delete_elem(&fdtable_meta, &key);
}

SEC("fentry/put_files_struct")
int BPF_PROG(fentry_put_files_struct, struct files_struct *files)
{
	stat_bump(CGFD_IDX_PUT_FILES);
	if (!files)
		return 0;
	int cnt = BPF_CORE_READ(files, count.counter);
	if (cnt != 1)
		return 0;
	stat_bump(CGFD_IDX_PUT_FILES_LASTREF);
	teardown_files(files);
	return 0;
}

SEC("kprobe/put_files_struct.part.0")
int BPF_KPROBE(kprobe_put_files_struct_part, struct files_struct *files)
{
	stat_bump(CGFD_IDX_PUT_FILES_LASTREF);
	teardown_files(files);
	return 0;
}

SEC("raw_tp/cgroup_attach_task")
int BPF_PROG(rtp_cgroup_attach_task, struct cgroup *dst, const char *path,
	     struct task_struct *leader, bool threadgroup)
{
	stat_bump(CGFD_IDX_MIGRATIONS);
	if (!leader)
		return 0;
	struct files_struct *files = BPF_CORE_READ(leader, files);
	if (!files)
		return 0;
	__u64 key = (__u64)files;
	struct fdtable_meta *m = bpf_map_lookup_elem(&fdtable_meta, &key);
	if (!m)
		return 0;

	__u64 new_id = BPF_CORE_READ(dst, kn, id);
	if (!new_id)
		return 0;

	__u64 old_id;
	__s32 cnt;

	if (read_iter_done()) {
		old_id = m->cgroup_id;
		cnt = m->fd_count;
		if (old_id == new_id)
			return 0;
		m->cgroup_id = new_id;
	} else {
		arena_spinlock_t __arena *lk = meta_lock_for(files);
		if (arena_spin_lock(lk)) {
			/* Lock retry exhausted; do the move under atomics. */
			old_id = m->cgroup_id;
			cnt = m->fd_count;
			if (old_id == new_id)
				return 0;
			m->cgroup_id = new_id;
		} else {
			old_id = m->cgroup_id;
			cnt = m->fd_count;
			if (old_id == new_id) {
				arena_spin_unlock(lk);
				return 0;
			}
			m->cgroup_id = new_id;
			arena_spin_unlock(lk);
		}
	}
	if (cnt > 0) {
		cg_counts_add(old_id, -(__s64)cnt);
		cg_counts_add(new_id, cnt);
	}
	return 0;
}

/* ----- bootstrap iter ----- */

SEC("iter/task")
int bootstrap_iter(struct bpf_iter__task *ctx)
{
	struct task_struct *task = ctx->task;
	if (!task)
		return 0;

	struct files_struct *files = BPF_CORE_READ(task, files);
	if (!files)
		return 0;

	__u64 cgid = cgid_of_task(task);
	__u64 key = (__u64)files;

	/*
	 * Synchronized with concurrent hooks: hooks are already attached
	 * but gated by `iter_done == 0`, so they take the same arena
	 * spinlock for this fd_table while we read+update meta and walk
	 * the bitmap. If our lock acquisition exhausts its retry budget
	 * (extreme contention only) we proceed without the lock — hooks
	 * may interleave bitmap mutations during the walk, contributing
	 * at most ±1 per concurrent op (bounded, observable as drift).
	 */
	arena_spinlock_t __arena *lk = meta_lock_for(files);
	int lock_held = (arena_spin_lock(lk) == 0);

	struct fdtable_meta *m = bpf_map_lookup_elem(&fdtable_meta, &key);
	if (m) {
		/*
		 * Already-known fd_table — either a CLONE_FILES sharer we
		 * already visited, or one that some hook lazy-created.
		 * Reconcile to the bitmap-walked count via delta.
		 */
		struct fdtable *fdt = BPF_CORE_READ(files, fdt);
		if (!fdt) {
			if (lock_held)
				arena_spin_unlock(lk);
			return 0;
		}
		__s32 walked = walk_open_fds(fdt);
		__s32 delta = walked - m->fd_count;
		m->fd_count = walked;
		__u64 cg_for_delta = m->cgroup_id;
		if (lock_held)
			arena_spin_unlock(lk);
		if (delta)
			cg_counts_add(cg_for_delta, delta);
		return 0;
	}

	struct fdtable *fdt = BPF_CORE_READ(files, fdt);
	if (!fdt) {
		if (lock_held)
			arena_spin_unlock(lk);
		return 0;
	}
	__s32 walked = walk_open_fds(fdt);

	struct fdtable_meta init = {};
	init.cgroup_id = cgid;
	init.fd_count = walked;
	int ret = bpf_map_update_elem(&fdtable_meta, &key, &init, BPF_NOEXIST);
	if (ret && ret != -EEXIST) {
		if (lock_held)
			arena_spin_unlock(lk);
		stat_bump(CGFD_IDX_META_FULL);
		return 0;
	}
	if (lock_held)
		arena_spin_unlock(lk);
	if (walked)
		cg_counts_add(cgid, walked);
	return 0;
}
