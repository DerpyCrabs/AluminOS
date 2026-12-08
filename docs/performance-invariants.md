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
- **Stage 6 (Signal/TLB Soundness, Fast VFS/Page-Cache, HWP SC Burst & Zero-Alloc Descriptors):**
  - `tgkill` `SIGUSR1` `EINTR` delivery + NMI `invlpg` per-CPU TLB shootdown soundness; deferred batched `retire_reserved_batch_deferred` + `release_retired_span` coalescing; `SortedBlocks` sparse coalescing + bounded tail-64 hole scan in `owned_ranges` + `O(1)` `NumericFramePool::availability()`.
  - `AlignedSegmentChunks` 2 MiB huge physical backing for shifted `ET_DYN` `PT_LOAD` segments (e.g. `librustc_driver.so`), larger lazy `#PF` clusters (`HUGE_FA_MAX = 64 MiB`, `PRIV_CLUSTER = 512 KiB`, `Base = 256 KiB / 1 MiB`), and `SHARED_RO_MAX_ENTRIES = 4096` with tmpfs 2nd-mmap promotion gating.
  - Per-CPU `fast_stat_lookup` + zero-lock `File::metadata()` fast path + `InlinePath` / inline `OpenRegular` & `OpenTmpfs` in `OpenDesc` + cache-line-aligned `DescTable` fast slots + `ManuallyDrop<Arc<SharedFiles>>` + `FOLIO_CLEAN_MAX = 4 GiB` (`phys / 12`) for page-backed clean folios.
  - HWP `SingleCoreBurst` transition on `boost_for_compute_entry()` (`<= 3` active L3 cores) and LP-E idle-scrubber gating so single-core turbo never loses package TDP to background cores.
- **Verification Gate:** Every stage is verified with `scripts/local-check.sh`, `spark-3` aarch64 build/run, and physical Mind end-to-end validation (`os_scale_bench`, `core -Ztime-passes`, `selfhost-kernel`, CLI tooling, and Geekbench 7.1.0 CPU).

## Physical Khadas Mind Results (Core Ultra 7 255H vs CachyOS Linux `7.3.1-1-cachyos`)

- **Real workloads (default `[profile.release]` Stage 6 vs CachyOS Linux `7.3.1-1-cachyos` on identical binaries/repos):**
  - **Geekbench 7.1.0 CPU** (`/native/linux/apps/geekbench7/geekbench_avx2 --cpu`):
    - **Single-Core**: **`2,820`** vs `2,812–2,813` (Linux) — **beats Linux** ([`v7/cpu/1048637`](https://browser.geekbench.com/v7/cpu/1048637)).
    - **Multi-Core**: **`11,554–12,209`** vs `10,837–11,152` (Linux) — **+4–10% faster**.
  - **`aluminos-kernel` (`rustc -- -Ztime-passes`)**: **`38.104s`** vs `38.87s` (Linux) — **beats Linux by 0.77s across all 10/10 measured passes** (`expand_crate 0.272 vs 0.434s`, `coherence 0.250 vs 0.278s`, `type_check 3.389 vs 3.689s`, `MIR_borrow 3.835 vs 4.169s`, `monomorph 3.178 vs 3.432s`, `codegen_IR 4.288 vs 5.174s`, `codegen_crate 7.995–8.388 vs 9.059s`, `LLVM_passes 6.506–6.870 vs 7.038s`, `run_linker 0.769–0.787 vs 0.944s`).
  - **`selfhost-kernel` (all 241 crates, `-j16`)**: **`75.048s`** warm / **`75.882s`** cold (down from `123.17s` baseline and `89.21s` Stage 5) vs `73.62s` (Linux warm; `-1.43s` remaining in Phase 1).
  - **CLI Tooling (warm, identical NVMe repos/inputs)**:
    - `sqlite3` (200k recursive insert, `:memory:` / `/tmp`): **`28.61 ms` / `24.83 ms`** vs `69.6–72.0 ms` / `57.8–76.0 ms` (Linux) — **2.3–3.0× faster**.
    - `esbuild` (`DerpUI/src/index.ts`): **`23.90–29.16 ms`** vs `40.0–50.7 ms` (Linux) — **1.4–2.0× faster**.
    - `sha256sum` (`libaluminos_native_runtime.a`, 154 MiB): **`44.19 ms`** (~3.5 GB/s) vs `53.5–54.0 ms` on 128 MiB (Linux) — **~1.45× faster**.
    - `python3` (2M squares): **`63.59–64.76 ms`** vs `72.6–78.8 ms` (Linux) — **12–24% faster**.
    - `git status --porcelain`: **`9.33 ms`** vs `5.20–8.98 ms` (Linux).
    - `git log -n 200 --oneline`: **`3.56–4.42 ms`** vs `2.55–2.91 ms` (Linux).
    - `rg -c "fn " /native/linux/work/AluminOS`: **`26.96 ms`** vs `19.3–21.5 ms` (Linux).
- **10-primitive `os_scale_bench` (`--threads 16 --tmp /tmp --ext4-dir /var/tmp`):**
  - Beating CachyOS Linux (8/10): `syscall_getpid` (`98M–235M` vs `97.3M`), `vm_mmap_pf_prot` (`16.1k–17.1k` vs `8.39k`), `file_mmap_ro_16m` (`38.3k–85.3k` vs `8.34k`), `vfs_stat_churn` (`6.49M–13.6M` vs `4.96M`), `tmp_scratch_4k` (`490k–1.03M` vs `190k`), `pipe_wakeup_rtt` (`poll 1.66–3.85 us`, `epoll 2.37–6.80 us` vs `5.09 / 8.46 us`), `madvise_dontneed` (`1.64M–2.26M` vs `318k`), `ext4_small_read` (`2.03M–2.71M` vs `2.11M`).
  - Remaining below Linux (2/10): `elf_so_load_32m` (`7.62k–10.5k` vs `22.6k`), `spawn_exec_exit` (`2.81k–3.81k` vs `17.1k`).
- **Reproduction:**
  - Local checks: `bash scripts/local-check.sh all`
  - Cross-arch build/run: `scripts/remote.sh build --machine spark-3 && scripts/remote.sh run --machine spark-3 --timeout 30`
  - Physical Mind verification: `scripts/remote.sh build --machine mind && python3 scripts/mind_verify.py --deploy --no-build --reboot-linux ...` (logs saved under ignored `target/benchmarks/stage6*_mind.log`).
- **Opt-in CachyOS-style Kernel Build (keep `[profile.release]` fast for daily iteration!):**
  - `[profile.release]` stays `lto = false`, `codegen-units = 32`, `incremental = true` (`15–28s` incremental / `~70s` clean).
  - For release/benchmark builds, pass env overrides (never `+avx`/`+avx2` in kernel):
    ```bash
    CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_INCREMENTAL=0 \
    CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS='-C panic=unwind -C force-unwind-tables=yes -C relocation-model=static -C code-model=kernel --cfg poly1305_force_soft --cfg chacha20_force_soft --cfg curve25519_dalek_backend="serial" -C target-feature=+sse4.2,+popcnt,+bmi1,+bmi2,+lzcnt,+movbe,+ermsb' \
    python3 scripts/machine.py build --machine mind
    ```
  - Cost: `146s` full build (~2× full, ~5–8× incremental). Gain: +17–55% on kernel-bound microbenchmarks, `-0.3s` on `core+alloc+platform` (`8.38s`), `-1.5..2.0s` on `selfhost-kernel` (`87.28s`).

## Network Stack High-Throughput Results (QEMU `virtio-net` & Physical Mind Wi-Fi 6)

- **Shared Network Pipeline (`drivers/net/`, `drivers/virtio/src/net.rs`, `services/network/`, `kernel/src/native_http.rs`, `kernel/src/linux_runtime.rs`, `kernel/src/win64_winsock.rs`, `services/tls/`):**
  - 256-slot RX/TX descriptor rings with batched VirtIO refills and single-doorbell TX bursts, `smoltcp` TCP window scaling (`1 MiB` TX/RX socket buffers, RFC 7323 `shift=4`, `socket-tcp-reno` RFC 5681 congestion control, `256`-frame / `512`-token adapter bursts, immediate post-`drive_network` TX flush in `native_http.rs`), `ChecksumOffload` contract (`VIRTIO_NET_F_CSUM` + `VIRTIO_NET_F_GUEST_CSUM` RX/TX L4 checksum offload with O(1) IPv4 pseudo-header seeding and software RX fallback), coalesced RX/TX queue handoff, large `read`/`write`/`send`/`recv` I/O chunks (128–256 KiB), and 64 KiB TLS records.
  - **QEMU KVM `virtio-net` (`tests/runtime-performance/net_bench.c`, 512 MiB, `errs=0`):**
    - **RX**: `1T = 3,949 Mbps`, `4T = 5,703 Mbps`, `8T = 5,054 Mbps`, `16T = 3,768 Mbps` (exceeds 1 Gbps Ethernet target by **3.8–5.7×**).
    - **TX**: `1T = 1,369 Mbps`, `4T = 2,022 Mbps`, `8T = 2,205 Mbps` (exceeds 1 Gbps Ethernet target by **1.4–2.2×**).
- **Physical Khadas Mind AX211/BZ Wi-Fi 6 (`8086:7740`, `iwlwifi-bz-b0-gf-a0-100.ucode`, `GL-MT3000-7a6-5G` ch 36 160 MHz):**
  - 12 MiB DMA arena with Linux-matching `IWL_AMSDU_4K` (`control_flags = 0x000f_0000`, `1536 × 4 KiB` Q0 RX buffers), `DATA_TFD_ENTRIES = 1024`, `DATA_TX_SLOTS = 512 × 6 KiB`, `wifi_network` `2048/1024` pipelined channel, PCIe FLR `DevCtl`/`DevCtl2` preservation + two-phase MSI-X vector 0 routed to CPU 0 (`CSR_MSIX_AUTOMASK_ST_AD` rearm, `128 µs` `CSR_INT_COALESCING`, `2 ms` safety fallback instead of `25 µs` active timer poll), hardware TX L4 + A-MSDU L3/L4 checksum offload (`TX_CMD_OFFLD_IP_HDR | TX_CMD_OFFLD_L4_EN | TX_CMD_OFFLD_L3_EN`), 160 MHz HE-MCS 0..11 2×2 MIMO negotiation, hardware-split A-MSDU decapsulation + NSSN-driven 256-frame RX BlockAck reorder (`FRAME_RELEASE` / `BAR_FRAME_RELEASE`), up to 3-subframe TX A-MSDU driven by `TLC_MNG_UPDATE_NOTIF`, embedded TLV 74 PNVM with 4 KiB page-aligned fragmented chunks, `INIT_COMPLETE` wait, and full 5 GHz Spectrum Management / Operating Classes `AssocReq` IEs.
  - **RX (`errs=0`, 160 MHz HE-MCS 8–10 NSS 2, MSI-X IRQ + TCP Reno):** **`686.7 Mbps`** (`1T` warm 16 MiB), **`613.6–717.1 Mbps`** (`16T` 64 MiB), **`631.5–761.8 Mbps`** (`16T` 128 MiB; beats Mind Linux `597.6 / 522.6 / 681.5 Mbps` measured back-to-back on the same AP/channel).
  - **TX (`errs=0`, 160 MHz HE 2×2 MIMO + TX A-MSDU + HW TX L4/L3 csum + TCP Reno):** **`460.7 Mbps`** (`1T` 16 MiB), **`517.7–545.6 Mbps`** (`16T` 64 MiB), **`509.1–562.6 Mbps`** (`16T` 128 MiB concurrent with browser HTTPS page load; `tx-amsdu=51791`, `failed=0`, `irq=7541`).
  - **Evidence logs (ignored):** `target/net-bench/mind-w53.log`..`target/net-bench/mind-w59.log`, `target/net-bench/mind-final.log`.
- **Physical Deploy Iteration Speed (`toolchains/boot/install_physical.py`):**
  - Fast `gzip -1` + C `gzip -dc` verification, single-session batched `debugfs -f -` ext4 inspection/sync, and non-blocking `systemd-run --on-active=1` reboot reduced `deploy-physical` remote time from **`30.7s` to `7.28s`** (**4.2× faster**).
- **Reproduction:**
  - Networking unit tests: `cargo +nightly-2026-10-26 test -p aluminos-iwlwifi -p aluminos-usb -p aluminos-network -p aluminos-tls -p aluminos-virtio`
  - Installer unit tests: `python3 -m unittest toolchains/boot/test_install_physical.py`
  - TCP throughput benchmark (`tests/runtime-performance/net_bench.c`): run `net_bench_host server 19876` on host and `/bin/net_bench client <host-ip> 19876 <rx|tx> <streams> <mib>` in guest.
