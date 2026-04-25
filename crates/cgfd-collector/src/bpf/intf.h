/* SPDX-License-Identifier: GPL-2.0 */
#ifndef __CGFD_INTF_H
#define __CGFD_INTF_H

/*
 * Indices into the `stats` BPF_MAP_TYPE_PERCPU_ARRAY.
 *
 * Slot 0 is the iter_done gate; slots 1..NR_STATS-1 are telemetry counters
 * surfaced via Snapshot::Health.
 */
enum cgfd_stat_idx {
	CGFD_IDX_ITER_DONE = 0,		/* 0 = scan in progress, 1 = scan done */
	CGFD_IDX_META_FULL,		/* fdtable_meta hash insert failures */
	CGFD_IDX_CG_FULL,		/* cg_counts insert failures */
	CGFD_IDX_UNDERFLOW,		/* close hook with fd_count <= 0 */
	CGFD_IDX_NEG_AT_TEARDOWN,	/* close_files with negative fd_count */
	CGFD_IDX_PUT_FILES,		/* put_files_struct hook entries */
	CGFD_IDX_PUT_FILES_LASTREF,	/* put_files_struct with count==1 */
	CGFD_IDX_PUT_FILES_DRAINED,	/* meta found and subtracted at teardown */
	CGFD_IDX_DUP_FD,		/* dup_fd fexit hits */
	CGFD_IDX_DUP_FD_WALKED,		/* sum of walked counts from dup_fd */
	CGFD_IDX_MIGRATIONS,		/* cgroup_attach_task hook fires */
	CGFD_NR_STATS,
};

#endif /* __CGFD_INTF_H */
