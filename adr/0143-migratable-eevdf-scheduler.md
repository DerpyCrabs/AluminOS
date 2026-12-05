# ADR 0143: Migratable EEVDF Thread Scheduler with Hybrid Capacity Placement

- Status: Accepted
- Date: 2026-12-05

## Context

AluminOS previously pinned every thread for life to the CPU selected at spawn time and dispatched per-CPU queues in round-robin order:

1. On hybrid Intel Arrow Lake-H (6P + 8E + 2LP-E), static worker placement could not safely use all 16 cores because a barrier straggler pinned to an LP-E core stalled the whole thread pool, forcing Win64 to expose only 14 cores.
2. Static placement forced workarounds such as `background_browser_throttled` (throttling visible browser repaints to 4 s when a Win64 app ran) and `web_content_home_ranked` (reserving a dedicated L3 E-core for `WebContent`) instead of packing low-utilization idle tasks onto LP-E cores and promoting them on demand.
3. Spurious IRQs and timers forced full context switches through the dispatcher even when the running task remained eligible.

## Decision

Replace fixed-home round-robin scheduling with a **Ready-only migratable EEVDF-lite scheduler** with asymmetric capacity-aware PELT-lite utilization and hybrid tier placement:

1. **EEVDF-lite Runqueues & `need_resched` Gating**:
   - Integer fixed-point virtual runtime (`vruntime`), virtual eligibility (`lag >= 0`), and earliest virtual deadline (`vdeadline`) with 3 classes (`Critical`, `Fair`, `Idle`) and Win32 priority mapping.
   - `prepare_preemption()` updates PELT utilization and gates dispatcher switches on `need_resched`, extending solo slices up to 100 ms (`SOLO_SLICE_NS`) to eliminate unnecessary timer ticks.

2. **Ready-Only Cross-CPU Migration & Work-Stealing (`SharedQueues` / `MSlot`)**:
   - Migratable tasks transfer ownership of a `Send` `Box<MSlot>` only while `State::Ready` (never while running or parked), preserving fixed `lifecycle_home` ownership for `try_join` via `Away` placeholders and a lock-free zombie return inbox.
   - Strict lock ordering (`Level 1 Core -> Level 2 single RunQueue -> Level 3 WaitDomain`) with zero nested RQ locks.
   - Every CPU boundary that resolves `current_cpu_index()` before masking IRQs (`arch/x86_64/irq_local.rs::disable_current`, `MappingGuard::enter`, `notify_cpu`, `record_win64_cpu`, `browser_guest::thread_context`, `ext4_channel::Channel::admits`, `personality/libc/runtime/src/activation.rs::Runtime::check`) masks local interrupts first so preemptive migration cannot cause CPU-mismatch TOCTOU failures.
   - `WaitDomain::park` records the executing CPU dynamically at park time; `MigrationGuard` pins tasks across non-migratable sections (`ext4_channel::Channel::call`, `personality_threads::reap`, `personality_threads::release_detached_tcb`, `native_operation::run_owned`).

3. **Asymmetric Hybrid Placement, Active Misfit Push/Pull & Foreground Boost**:
   - `Topology::from_ranks` classifies `Performance` (`capacity = 1024`, ordered by `itmt_rank`), `Efficiency`, and `LowPower` (with 0.85x no-L3 penalty).
   - Low-utilization tasks (`util < 100`, unboosted) pack onto LP-E cores so P/E cores enter deep C10.
   - Compute tasks (`util >= 100`) and boosted interactive tasks (`boost_foreground(900, now + 100 ms)` on input) prefer idle ITMT-favored P-cores (`P > E > LP-E`).
   - Idle P/E cores steal queued work via `try_steal_idle` or arm `pull_req` + coalesced IPI to cooperatively pull migratable `MISFIT` tasks off slower cores; misfit tasks also actively push to idle faster cores on yield/tick.
   - Conditional 1 ms misfit tick cap applies only when a faster allowed core is idle or requested a pull, keeping full-chip multi-core timer overhead low.

4. **Dekker TLB Shootdown Protocol for Migrating Win64 Threads**:
   - `Host::migrated_in(WIN64_TASK_TAG)` atomically joins `WIN64_CPU_MASK` (`fetch_or(..., SeqCst)`) and reloads local CR3 on first join under local IRQ mask.
   - `VirtualProtect` (`protect_reserved_dynamic`) publishes PTEs, executes `fence(SeqCst)`, then loads `WIN64_CPU_MASK` (`SeqCst`) to determine the NMI shootdown mask.

5. **16-Core Win64 & Migratable Browser Pthreads**:
   - Win64 exposes all 16 cores (`win64_cpu_count() == cpu_count()`) with migratable workers and handle-sharded `OPEN_READ_FILES`.
   - `WebContent` and general browser pthreads spawn migratable across APs (`all & !1`), while explicitly pinned device/owner threads (GPU compositor on CPU 0, audio owners, NVK dispatch, SMP probes) remain pinned.
   - `background_browser_throttled` and `web_content_home_ranked` are deleted; visible browser rendering always runs at native cadence while idle caret blinks pack automatically onto LP-E.

## Consequences

- **Performance (bare-metal Khadas Mind 2s, Intel Core Ultra 7 255H, Peltier-cooled)**:
  - Geekbench 7.1.0 Multi-Core improves from 10,542 (14-core static) to 11,019–11,137 (16-core migratable, exceeding native Linux 10,837) with 11.7x fewer timer IRQs and unthrottled visible browser rendering.
  - Win64 Firefox Speedometer 3.0 improves from 22.2 +/- 1.5 to 23.9 +/- 1.1 (up to 26.1 +/- 0.34) with zero faults.
  - Win64 `rg -c -j 16` completes in 0.47 s.
- **Portability**: Same scheduler core runs on both `x86_64` (hybrid Arrow Lake-H) and `aarch64` (`spark-3` uniform SMP) with `unsafe_budget.toml` reduced (26 -> 23 in `kernel/scheduler/src/lib.rs`, zero increases elsewhere).
