# Performance Invariants & Scalability Roadmap

This document defines the closed set of architectural invariants required for AluminOS to match or beat Linux across arbitrary multi-core workloads (compilers, linkers, databases, browsers, games, runtimes) without per-application workarounds.

Grounded in *An Analysis of Linux Scalability to Many Cores* (OSDI '10), *RadixVM* (EuroSys '13), *The Scalable Commutativity Rule* / `sv6` (SOSP '13), and production architectures across Linux 6.x–7.x (Folios, RCU-walk, Maple Tree, per-VMA locks, EEVDF), FreeBSD (`vm_object`, UMA), Windows NT (Section Objects), and Fuchsia/Zircon (VMO/VMAR).

## Core Rule

> **Commutativity Rule:** Any two OS operations whose observable outcome does not depend on their execution order must execute without contending on shared mutable cache lines, global spinlocks, or global broadcast interrupts.

In AluminOS's single-address-space Ring-0 design (`docs/02-design-direction.md`), avoiding `CR3` switches and user/kernel copies is a structural advantage, but global locks and unbatched `u64::MAX` NMI TLB shootdowns penalize all cores simultaneously.

## The Seven Fundamental Invariants

1. **Per-CPU & Lock-Free Hot Paths**
   - Syscall entry, `#PF` resolution, and preemption identify the running thread/process from per-CPU state (`gs`), never via a global `PROCESSES` spinlock or `O(HWM)` scan of `THREAD_SLOTS`.
   - Read hits in `vfs_cache` and `file_cache` never dirty shared cache lines (per-CPU counters, no `clock.fetch_add` on reads, `AtomicU32` handle refcounts).
   - No global `IF=0` spinlocks on unused paths (e.g., `Channel::locks` when no POSIX locks exist; `lseek` metadata when `whence != SEEK_END`).

2. **Unified Page Cache ↔ VM (`mmap`, ELF, `/tmp`)**
   - Immutable RO/RX file mappings (`.so`, ELF binaries, `.rlib`s) share physical pages (and, in SAS, clean RO/RX virtual reservations) across processes instead of duplicating RAM and copying per process.
   - `file_cache` serves large (`>= 1 MiB`) read-only files cleanly; `ensure_committed_mode(..., zero_fill = false)` does not zero memory immediately overwritten by `read_at`.
   - Process stacks (8 MiB) commit lazily via `#PF` demand paging.

3. **Scoped & Batched TLB Shootdowns**
   - `protect_committed_inner`, `decommit_owned_inner`, and `retire_reserved_inner` batch TLB invalidations to a single range shootdown per operation.
   - Fresh, unpublished mappings use local-only `invlpg` (`protect_reserved_masked(1 << cpu)`) instead of all-CPU NMIs; process exit batches `retire_all()` invalidation and tracks per-process active CPU masks.

4. **Lockless VFS with Targeted Invalidation & In-Memory `tmpfs`**
   - Positive and negative dentries for paths without symlinks are invalidated strictly by `(parent_ino, name)` or target `ino`, never wiped globally by `NAMESPACE_GEN` or `bump_icache_epoch()`.
   - Read/stat misses and `rename()` never trigger a global `materialize_all_if_pending()` across unrelated processes.
   - `/tmp` (and `/native/linux/tmp`) is backed by an in-memory `tmpfs` built on kernel pages/folios, keeping compiler scratch files completely off ext4.

5. **Indexed, Async, Multi-Queue Storage (ext4)**
   - Directories support ext4 `htree` (`O(log N)`, no 64-block/256 KiB wall).
   - `SYS_LINK`/`SYS_LINKAT` maps directly to ext4 hardlinks (eliminating Cargo artifact copies).
   - `rename()` reuses a single parent handle within the same directory, preserves unrelated `LookupCache`/readahead state, and avoids unnecessary `FLUSH+FUA` when no victim blocks are freed.
   - Small (`< 64 KiB`) dirty writes use per-CPU `folio_pool` buffers instead of the global `HEAP`.

6. **Event-Driven Blocking & Work-Conserving SMP Wakeups**
   - Zero busy-yield loops: `poll`, `ppoll`, `epoll_wait`, `wait4`, `futex`, and `pipe` block exclusively via `WaitToken` waitqueues.
   - `collect_shared_wakes` routes woken migratable tasks through `select_target_cpu()` and `kick_idle_peer()` so awakened work never strands on a busy CPU while peers idle.
   - Waitqueues and thread-pool capacities scale to multi-process `-j16` bursts without serializing OS thread creation.

7. **Fast Process Lifecycle & Cross-Process Reuse**
   - `vfork`/`posix_spawn` wakes the parent without serializing across the child's full ELF load and stack commit.
   - Shared RO/RX library images and `libc.so` symbol offsets are cached across process lifetimes.

## Execution Roadmap

- **Stage 0 (Oracle & Baseline):** Permanent 7-primitive scalability benchmark (`1` vs `16` threads/cores) run on Mind Linux and AluminOS QEMU KVM.
- **Stage 1 (Core Runtime, TLB & Scheduler):** Per-CPU thread/process dispatch, batched/scoped `protect_reserved` and `retire_all`, `WaitToken` for `poll`/`epoll_wait`, wakeup placement (`select_target_cpu` + `kick_idle_peer`), lazy 8 MiB stack, `libc.so` offset cache, fast `close`/`lseek`.
- **Stage 2 (Unified Shared RO/RX `mmap` & `tmpfs`):** Fix `same_file_reuse`, cross-process RO/RX shared file mapping cache, lift `>= 1 MiB` `file_cache` read bypass, skip pre-read zeroing, mount in-memory `tmpfs` on `/tmp` and `/native/linux/tmp`.
- **Stage 3 (VFS Precision & ext4 Scaling):** Remove global `NAMESPACE_GEN`/`ICACHE_EPOCH` storms and `materialize_all_if_pending` stalls, wire `SYS_LINK`, optimize `rename()`, per-CPU VFS stats & `AtomicU32` `open_handles`, add ext4 `htree` and `folio_pool` small dirty buffers.
- **Verification Gate:** Every stage is verified with `scripts/local-check.sh`, 16-vCPU QEMU KVM scalability oracle, `spark-3` aarch64 build/run, and physical Mind end-to-end validation (`selfhost-kernel` + Geekbench 7.1.0 CPU).
