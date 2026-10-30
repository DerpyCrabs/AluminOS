# Goal 1c x86 SMP verification

All four x86 guest stages have a GREEN run on spark-2 under the pinned q35,
exactly four-CPU, single-thread TCG profile. ARM/KVM service regressions pass at four CPUs and one shared home. All16
existing one-CPU x86 images and the preserved one-CPU Browser also pass.
`X86-SMP-DEFERRED` is removed. A prior x86 Browser allocation failure remains
retained as an unresolved observation; it did not recur in the accepted
four-CPU run.

These protocol results do **not** establish desktop usability. The original
color/count and Ctrl+L gates missed visibly corrupted document glyphs, a block
cursor, pointer latency/trails and failure to focus the address field by click.
The earlier visual review missed the damaged glyphs. Follow-up executable
physical-input/scanout regressions live in `tests/browser-usability/`; their
failed runs and diagnostic traces are retained under ignored/external output.

The usability follow-up now passes its complete x86/four-CPU scanout/input gate
on both Sparks. The same stable-A/D mapping owner passes bring-up, the256-round
mapping/fault gate, million-wakeup gate and retained-runtime gate again on
spark-2, with logs under `run.yAF9JeRQ/target/usability/guest-*-01.log`. The final
full Browser closure passes in `run-1793384587716641122-591921`; its genuine
forced response-console contention must retain the header record. The skipped
shootdown negative still detects the stale CPU2 translation on spark-3 in
`run-1793384668508340438-1783167`. See
[`tests/browser-usability/README.md`](../../../browser-usability/README.md) for
the current timings, one-CPU/ARM regressions and complete artifact roots.

| Stage | Verified outcome | Retained GREEN runs |
| --- | --- | --- |
| 1 | Exact Limine MP/enabled-MADT reconciliation; private GDT/TSS/IST; genuine local deadline IRQ and CPU0 IPI on all four homes | `run.PlQIX8Ul`, final stack-acquire regression `run.mRxnu2Kh` |
| 2 |256 allocations/maps/unmaps and512 protects per home;1024 peer primings, RO faults, restored RW reads and unmap faults per home; exact backing restoration | `run.LbsfsAFk`, final `run.dg3qotNi` |
| 2 negative | CPU2 deliberately ACKs without flushing and reads retired backing; other homes fault; backing retained and exact expected failure exit35 | `run.qIZvszpq` |
| 3 |1000000 wakes,250000 receipts per home, zero losses; real HLT/IPI idle and deadline IRQs; fixed GS homes/isolated FS TLS; actual foreign/stale/order token rejection; joined task backing restored | `run.yb8XriHh`, latest LAPIC regression `run.5h0TY401` |
| Native Host | CPU0 Runtime/IDT/device bindings retained;1024 mapping turns, eight joined tasks,32 priming/unmap-fault rounds on every CPU and exact backing restoration | `run.ErHU3EUb` |
| 4 | Genuine public pthread fixture across all APs, Rust owned worker panic, real remote HTTP wake and preserved Browser desktop/HTTPS closure | `run.SAUljzXS` |

The stage2 owner records4096 transactions,3072 contended acquisitions and10752
NMI completions inside actual masked mapping-lock waits. Stage3's observed
HLT/IPI counts are correctness evidence, not performance measurements.

## Stage4 interpretation and proof

The user confirmed that “workers on CPUs1–3” means the fixed placement policy
plus the genuine pthread fixture on every AP. Preserve the frozen Browser's
existing engine execution semantics; introduce no browser parallelism and
rebuild no archive. The classifier distinguishes fixture and engine entry phases.

The real public mlibc fixture creates four children on homes1/2/3/1. Each uses
an authenticated actual FS TCB, checks isolated errno/TLS/pthread identity over
128 yields, participates in1024 public mutex/condition turns, and returns through
ordinary mlibc teardown and four actual pthread_join calls. The CPU2 owned Rust
operation panics, destroys its owner exactly once and returns42 through the
pthread boundary; CPU3 progresses during unwind. This fixture does not unwind
through C frames or fabricate thread/TLS identities.

`run.SAUljzXS` then enters the original archive, whose one existing C++ pthread
is on home2 after the fixture. HTTP on home2 publishes a real notification to
the owner on home0. Genuine reserved MSI-X bindings route NIC/input interrupts
to home2. The unchanged desktop case passes both nonce-bound HTTPS loads,
108 ordered input ACKs, IME preedit/Pinyin, clipboard, resize/chrome/final raster
checks and acknowledged host-QMP quit: exit0, no timeout, result=Ok(Pass).
This older result supplies protocol-sequence evidence; the visual-review defect
and subsequent desktop acceptance are documented in the usability follow-up.

Its log root is `run-1793374262180149622-2887144`, case directory
`x86_64-browser-smp-1793374292668951228-2887144`. Raw local evidence is under
`target/remote-evidence/spark-2/run.SAUljzXS/logs/`; the retained runner is
`spark-2:/home/crab/Projects/AluminOS-runs/run.SAUljzXS/`. The diagnostic PNG copy
is ignored at `target/goal1c/browser-preview/smp-final.png`.

## Launch and ownership contracts

The separate SMP QEMU SHA256 is
`588251a9f278946869b9f74f7a65854c377f86021cf244fb9a389ed657ecb37c`.
Its explicit `tcg-tsc-deadline-smp=on` requires exactly four CPUs and
`-accel tcg,thread=single`; its reviewed CPU frequency is1GHz. Ordinary one-CPU
images retain their original QEMU, CPU options and launch contracts. BrowserSmp
has its own closed8GiB v6 network contract for public browsing; arbitrary CPU/accelerator/count/
memory changes, duplicate options and icount are rejected by executable tests.
The candidate's11 real-QEMU launch-policy cases are retained in its
`proof/launch-policy-02/` archive, alongside the first run.

One `kernel/src/shared_mappings.rs` owner serializes both architecture backends.
ARM retains its privileged boundary and broadcast TLBI sequence. x86 breaks
leaves to absent, Release-publishes its epoch, sends NMI-delivery-mode LAPIC
IPIs to every other admitted root holder, and Acquire-observes every matching
Release ACK before make or backing retirement. Private IST1 NMI entry reloads
the authenticated shared CR3 without Rust/locks/allocation/dispatch; PGE/PCIDE
are rejected. Five-second or finite-poll ACK timeout is fatal with backing and
transaction retained. NMI delivery makes progress while IF=0 mapping-lock
waiters would block a maskable IPI. Nonzero replacement leaves require a second
completed epoch. ADR0116 records the full break-before-make protocol.

Native CPU0 retains its original Runtime, device bindings and timer. APs own
private exception/IRQ resources and per-CPU deadline compares. GS is fixed CPU
identity, FS is ABI task TLS under ADR0059. Same-CPU LIFO IRQ tokens span idle's
WaitDomain epoch/IRQ recheck and deadline programming before `STI; HLT; CLI`.
The STI shadow closes check-to-halt. Shared scheduler, executor, personality
and service implementations acquire no x86 cfgs. The neutral service adapter
consumes authentic PCI/DMA sources and live destinations: x86 reserves real MSI
bindings, while ARM retains its real ITS ownership path. No fake GIC/ITS resource
or successful unsupported route is returned on x86.

Acquire/Release and lock discipline remain mandatory despite TSO. Relaxed
metrics do not publish readiness or confer ownership. The memory gate forces
known-point vCPU handoffs by retaining the first real owner until a masked peer
contends. Scheduler/pthread gates deliberately yield and park. The pinned QEMU
rejects icount. Round-robin TCG checks protocol correctness, not simultaneous
execution; ARM/KVM supplies concurrent coverage of the same shared code.

**x86 concurrency under KVM is unverified.** The pinned TCG closure exposes
xAPIC. x2APIC is selected by CPUID in both primary and secondary LAPIC paths and
has host admission tests, but no x2APIC runtime acceptance. Future x86-hardware
KVM qualification must cover both modes, simultaneous mapping initiators and
all-peer revocation faults plus the negative control, a million lossless wakes,
HLT/IRQ races, private timer/IST/token state, fixed-home pthread TLS/joins and
executor ownership, peer progress during panic, and the same Browser closure.
No x86 performance acceptance is claimed or required.

## Regression and failure retention

| Observation | Result and retained location |
| --- | --- |
| Complete post-BBM one-CPU image set | First14 plus host suite `run.Ft80Ampi`; serialized network `run.gp4t6ilQ` and CXX `run.0vQTo2Hd` |
| Final primary-LAPIC one-CPU matrix | All16 guest verdicts pass in `run.0rtlOSyl`; standalone text-host suite initially hit crates.io DNS failure, then text/boot-HTTPS/HTTPS suites pass offline from existing cache in that same tree |
| Preserved one-CPU Browser | `run.ZXjzD0Wp`, post-BBM `run.xr81UYhN`, final `run.jTcsw5Yu`: full HTTPS/input/raster/clean-quit closure |
| Full host suite | Final completed-tree PASS `run.SsRDgOKw/target/final-host-offline-01.log` (offline cache; host/architecture/native-contract checks). Earlier `run.sfD5jD8M` and `run.b5pacJvl` pass; the latter's initial8443 collision is retained |
| ARM shared-owner extraction | Full ARM/KVM memory gate `run.KmFBsTl3` passes with the common owner |
| ARM neutral service routes | Full four-CPU `run.tXyt2yml` and one-CPU shared-home `run.mdpLL3PM` PASS: real pthread/TLS/mutex/condition/joins,64 owner deliveries amid64 source wakes, real HTTPS, and complete shutdown. Four-CPU additionally proves actual NIC IRQ, WFI/SGI and HTTP worker-panic peer progress/join42 |
| Browser allocation observation | `run.diCKSkvr` passes genuine pthread/panic proof and enters the archive, then fails AnonAllocate during interaction. It remains RED. Failure does not recur with frame-failure diagnostics in GREEN `run.SAUljzXS`; cause remains unresolved |
| Initial stronger fixture | `run.SpX77h4g` retains DNS download failure, redundant10s owner-poll timeout and diagnostic replays. The fixture takes about25s under TCG; owner now waits through actual pthread_join instead of an unrelated extra deadline |
| Earlier Browser interpretation | `run.KGrPRI92` completes desktop/HTTPS but is RED under the then-stricter all-engine-AP interpretation; native-only panic tasks from that version are superseded by the real public-pthread fixture |
| ARM fixture counter failure | `run.vFYViEfa` and `run.aekV8k8e` time out after synchronization. Diagnostic04 identifies the exact enqueue-notification count assertion: the generic hook also counts device-source wakes. The corrected fixture separates those counts and deliberately injects64 source wakes. `run.Uzag4I2R` then reaches the HTTP-panic assertion; `run.rHemVUbX` identifies its exact peer-progress timeout: CPU0 was required to advance but was not woken. The fixture now wakes all required peers0/1/3 and passes in `run.tXyt2yml` |
| Earlier memory observations | `run.dftOvVFr`: genuine8-round run rejected by full256-round verifier. `run.Kiqkh8DR`:600s timeout, separate replay shows monotonic rounds3/7/12; retained and not acceptance |
| Earlier source/launch failures | `run.fuIHdzut`: v4 module mislabeled v2, fixed with executable regression. `run.erZOJUsE`/`run.V885jZyP`: old ignored evidence symlink rejected. Browser freezer failures `run.59tTF6ll`/`run.ZD1Jg4Cv` lead to exact historical source fixtures with unchanged archive pins |
| Earlier Browser fixture windows | `run.XL7i9jtx`: finite clock cutoff; `run.ymo0RU7W`: TLS handshake cutoff. Browser now uses its authenticated450s window and matching30s TLS handshake bound; ordinary network/CXX remain300s/5s. Boundary and delayed-ClientHello regressions pass |

The ARM activation default freezer rejects the pre-existing runtime-v1.h mismatch
in `run.Ce6hhvNx`. Its explicit unchanged candidate is
`osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c`.
Replays stay separate: stale boot-time modules can fail Clock admission before
native startup; used-VARS and readonly-VARS attempts do not diagnose the later
fixture. Diagnostic04 copies fresh writable pinned VARS and refreshes only a
separate diagnostic FAT's timestamp; it supplies no acceptance claim.

## Reproduction and archives

```sh
scripts/remote.sh run --target x86_64 --case smp --timeout 90
scripts/remote.sh run --target x86_64 --case smp-memory --timeout 1800
ALUMINOS_X86_SMP_NEGATIVE=1 scripts/remote.sh run --target x86_64 --case smp-memory --timeout 120
scripts/remote.sh run --target x86_64 --case smp-scheduler --timeout 660
scripts/remote.sh run --target x86_64 --case smp-runtime --timeout 1800
scripts/remote.sh run --target x86_64 --case browser-smp --timeout 440
scripts/remote.sh test --target x86_64 --timeout 120
```

To revalidate retained Browser data without running a guest, set
`ALUMINOS_RETAINED_X86_BROWSER` to its absolute case directory and run
`cargo +nightly-2026-10-26 test --locked -p xtask --test network retained_x86_smp_browser_revalidation -- --ignored`.
This checks archived data; it does not replace a real guest run.

Serialize real network/Browser/CXX runs on each runner: the reviewed HTTPS
fixture binds8443. Generated source manifests, argv, image/firmware hashes,
serial/QMP/HTTPS logs, pixels and failed diagnostics remain in ignored
`target/remote-evidence/<runner>/<run>/` or retained
`<runner>:/home/crab/Projects/AluminOS-runs/<run>/` trees. Complete raw data is
preserved; no run dump is force-added or copied into this source directory.
