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

- **Stage 0 (Oracle & Baseline):** Permanent 10-primitive scalability benchmark (`tests/runtime-performance/os_scale_bench.c`, `1` vs `16` threads/cores) covering `syscall_getpid`, `vm_mmap_pf_prot`, `file_mmap_ro_16m`, `vfs_stat_churn`, `tmp_scratch_4k`, `pipe_wakeup_rtt`, `spawn_exec_exit`, `elf_so_load_32m`, `madvise_dontneed` (including `/proc/sys/vm/overcommit_memory` and lazy `MAP_FIXED|MAP_ANON`), and `ext4_small_read`, with `--gate-mind` thresholds pinned to Mind CachyOS Linux (`7.3.1-1-cachyos`).
- **Stage 1 (Core Runtime, TLB & Scheduler):** Per-CPU thread/process dispatch, batched/scoped `protect_reserved` and `retire_all`, `WaitToken` for `poll`/`epoll_wait`, wakeup placement (`select_target_cpu` + `kick_idle_peer`), lazy 8 MiB stack, `libc.so` offset cache, fast `close`/`lseek`.
- **Stage 2 (Unified Shared RO/RX `mmap` & `tmpfs`):** Fix `same_file_reuse`, cross-process RO/RX shared file mapping cache, lift `>= 1 MiB` `file_cache` read bypass, skip pre-read zeroing, mount in-memory `tmpfs` on `/tmp` and `/native/linux/tmp`.
- **Stage 3 (VFS Precision & ext4 Scaling):** Remove global `NAMESPACE_GEN`/`ICACHE_EPOCH` storms and `materialize_all_if_pending` stalls, wire `SYS_LINK`, optimize `rename()`, per-CPU VFS stats & `AtomicU32` `open_handles`, add ext4 `htree` and `folio_pool` small dirty buffers.
- **Stage 4 (Demand-Paged Shared Physical ELF/`.so` Aliasing & Linux Parity):** `SharedPhysExtent` + 2 MiB huge `ReadExecute` iTLB pages + demand-paged `SharedFileBacking` (`O(1)` `mmap`/`MAP_FIXED` + shared 2 MiB RO/RX `#PF` + 4 KiB CoW `.data`), `EXEC_STACK_POOL`, per-process `used_cpus` scoped TLB shootdowns, un-serialized `posix_spawn`, 16-shard `TmpfsDir`, zero-alloc VFS/pipe buffers, and pure-ASM per-CPU `ALUMINOS_LINUX_FAST_CACHE` syscall entry.
- **Stage 5 (Allocator Parity, Huge-VA Segregation & `HostMappings` Scaling):**
  - Expose `/proc/sys/vm/overcommit_memory` (`0`) and `/proc/sys/vm/max_map_count` (`1048576`) so `jemalloc` does not fall back to 1.1M `MAP_FIXED|MAP_ANON` calls; handle `>= 2 MiB` `MAP_FIXED|MAP_ANON` RW/PROT_NONE lazily and intersect `madvise(MADV_DONTNEED)` with committed pages (`<= 4 MiB` in-place streaming zero under `vm.read()`).
  - Lock-free-claim direct-indexed `DescTable` (`256` inline slots + per-slot `RwLock`), per-key `SHARED_FILE_INFLIGHT` loaders, combined `file_cache` open probes, `Frames::recycle_zeroed_2m` for lost `#PF` lock races, and `MAP_STACK` `allow_huge = false` (64 KiB stack chunks).
  - Dedicated 8 TiB `huge_owned_ranges` VA window (`[12 TiB..20 TiB)`) keeping 4 KiB `PT`s out of 2 MiB `PD` slots, vacant-PD `extend_mapping_inner::<4>`, batched Level-3 `PT` walks + `O(512)` linear new-table readback in `OwnedPlan`, batched `begin_checked_controls`/`finish_checked_controls` per transaction, and `max_phys_end` block skipping in `IndexedManifest`.
- **Verification Gate:** Every stage is verified with `scripts/local-check.sh`, `spark-3` aarch64 build/run, and physical Mind end-to-end validation (`os_scale_bench`, `core -Ztime-passes`, `selfhost-kernel`, and Geekbench 7.1.0 CPU).

## Physical Khadas Mind Results (Core Ultra 7 255H vs CachyOS Linux `7.3.1-1-cachyos`)

- **Real workloads (default `[profile.release]` / opt-in ThinLTO+ISA vs CachyOS Linux):**
  - `core -Ztime-passes` (warm): `6.325s` / `6.212s` vs `6.292s` (Linux).
  - `core + compiler_builtins + alloc + aluminos-platform` (`-Zbuild-std=core,alloc`): `8.67s` / `8.38s` vs `8.73s` (Linux) — both beat Linux.
  - `selfhost-kernel` (241 crates, `-j16`): `89.21s` / `87.28s` (down from `123.17s`; `HostMappings` wait `39.47s -> 3.51s`, `#PF` `104.4s -> 17.6s`, `mmap` `353.6s -> 3.46s`) vs `70.21s` (Linux). Remaining gap is concentrated in the `t=0..20s` wave of ~30 `build.rs` + `clang`/`ld` invocations (`+9.6s`) and final `aluminos-kernel` crate (`+4.0s`).
  - Geekbench 7.1.0 CPU: MC `12,044` vs `10,833` (+11.2%); SC `2,795` vs `2,822`.
- **10-primitive `os_scale_bench` (`--threads 16 --tmp /tmp --ext4-dir /var/tmp`):**
  - Beating CachyOS Linux (7–8/10): `syscall_getpid` (`173.7M` vs `97.3M`), `vm_mmap_pf_prot` (`13.4k–15.6k` vs `8.39k`), `file_mmap_ro_16m` (`149k–191k` vs `8.34k`), `tmp_scratch_4k` (`868k–987k` vs `190k`), `pipe_wakeup_rtt` (`poll 3.7–4.6 us`, `epoll 1.5–6.7 us` vs `5.09 / 8.46 us`), `madvise_dontneed` (`1.67M–1.72M` vs `318k`), `ext4_small_read` (`2.20M–2.25M` vs `2.11M`).
  - Remaining below Linux: `vfs_stat_churn` (`2.53M–3.16M` vs `4.96M`), `elf_so_load_32m` (`5.20k–7.20k` vs `22.6k`), `spawn_exec_exit` (`3.13k–3.25k` vs `17.1k`).
- **Opt-in CachyOS-style Kernel Build (keep `[profile.release]` fast for daily iteration!):**
  - `[profile.release]` stays `lto = false`, `codegen-units = 32`, `incremental = true` (`15–28s` incremental / `~70s` clean).
  - For release/benchmark builds, pass env overrides (never `+avx`/`+avx2` in kernel):
    ```bash
    CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_INCREMENTAL=0 \
    CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS='-C panic=unwind -C force-unwind-tables=yes -C relocation-model=static -C code-model=kernel --cfg poly1305_force_soft --cfg chacha20_force_soft --cfg curve25519_dalek_backend="serial" -C target-feature=+sse4.2,+popcnt,+bmi1,+bmi2,+lzcnt,+movbe,+ermsb' \
    python3 scripts/machine.py build --machine mind
    ```
  - Cost: `146s` full build (~2× full, ~5–8× incremental). Gain: +17–55% on kernel-bound microbenchmarks, `-0.3s` on `core+alloc+platform` (`8.38s`), `-1.5..2.0s` on `selfhost-kernel` (`87.28s`).
