# Desktop UX baseline: findings and next fixes

## SMP desktop default (2026-11-02)

The ordinary desktop now boots the same SMP kernel with four vCPUs by default;
`--cpus 1` selects the single-CPU regression without rebuilding. Guest online
masks are checked against QEMU topology. The transition exposed and fixed an
x86 lost-deadline wakeup, inconsistent BSP/AP KVM counter-frequency admission,
preemptible HTTP mutex ownership, and missing native surface/snapshot heap demand
admission. The timer regression fails on the previous production transaction.

Final runs pass all six selected stages (initial readiness, audio, userflow,
independent compositor progress, context menus, cleanup), with complete guest
revision-to-scanout measurements and QMP quit/reap:

- mind: `target/desktop-flow/shared-final18-{4,1}`, same `image-shared-smp18`.
- Spark1: `target/desktop-flow/smp{4,1}-final12`, same `image-arm-smp12`.

Reproduce using the existing adapter arguments in each run's launch/image
records, `--stages userflow,menus,compositor-progress,audio`, and a fresh output
path. Omit `--cpus` for the default four; add `--cpus 1` for the control. Local
copies of results/topology/traces are in `artifacts/shared-runtime/final18-{4,1}`
and `artifacts/shared-runtime/arm-final{4,1}-12`. Earlier failures are retained.

Builds use the persistent `scripts/remote.sh` runner trees. Host checks passed
in `target/remote-evidence/mind/run.r8ThXPxK/`; later shared-port admission checks
are in `artifacts/shared-runtime/ports-tests.log`. Raw builds, failed attempts,
traces and final summaries are retained under `artifacts/shared-runtime/` and
`AluminOS-build/target/desktop-flow/` on mind/Spark1. No personal desktop guest
was launched or changed.

ARM qualification uses the existing `gc-enumeration0cdf-draft01` memory/GC
candidate (`238df632…`). The earlier `osrasterinterface01` bundle exhausted its
256 MiB aligned backing allocation during the combined workload; that failed
run remains at Spark1 `target/desktop-flow/smp4-final/`. This does not promote
that older bundle or establish an application-startup speedup from SMP alone.


The reviewed [Memory06 corrected03 pair](MEMORY06.md#corrected03-observed-pair)
completed once with guest source116 and separately pinned host mode admission.
Eager passes6/11 then fails native aligned backing allocation during audio;
reserve passes9/11 including the existing audio gate and readable Google.
Reserve has actual native read/complete, guest POST/poll, independent HOST final
status and exact copied bytes/ACK, but its modal-covered row measurement blocks
Cut/Move. Ordered window cleanup fails separately from successful owned process
teardown. Both remain **unqualified**; raw evidence is in Spark1's
`target/memory06-corrected03/`. The earlier mode veto and all prior failed runs
remain unchanged, with no rescue or retry.

The separate reviewed [Memory05 pair](MEMORY05.md#observed-pair) completed once
on frozen9ed source: eager passes6/11 stages then fails native aligned backing
allocation during audio; reserve passes8/11 including exact text save, the
existing waveform gate and ordinary HTTPS. Reserve clipboard copy is incomplete,
Google blocks on the visible filled-launcher-field oracle, and workflow cleanup
is partial. Both remain **unqualified**, despite wrapper/QEMU exit0 and successful
owned process cleanup. All raw failures remain in Spark1's `target/memory05/`;
no repair or retry followed. The older Memory04 failures below are unchanged
and no cause is assigned to its reserve stall.

The owned display preflight now distinguishes an already-active initial extent
from a requested change. Only an exact VNC initial/requested match permits latest
full-serial native and Page extents plus a newly captured complete PPM; a changed
extent still requires both markers after the request. This is initial-mode proof,
not a reconnect/generation claim. Five Spark1 controls pass via
`python3 -B tests/desktop-ux/test_display.py`. Raw log:
`AluminOS-perf-20261031-t3-e47bbcd0/target/display-initial01.log`.
The same frozen memory01 eager image subsequently admitted 1920×1080 and passed
rendered initial/second Library and Source browsing in `target/memory02/eager/`;
the actual populated body and shell overlay were inspected. Both memory01
preflight failures remain archived. This does not qualify the memory workload.

The verbose ARM workflow additionally gates the first launcher input on its
latest view2 nonuniform overlay proof matching newly captured raster pixels.
Missing, stale, mismatched and wrong-view proof rejects; no input retry or
dimensions-only fallback is used. Existing x86 readiness behavior is unchanged.
Six final Spark1 display controls pass in `target/display-painted-final01/`;
both actual memory04 initial captures independently replay against the final
helper (`raw-replay.json`). The executed helper differs only in a diagnostic
field name (`shell_overlay_sha` was a 16-digit FNV fingerprint, now correctly
`shell_overlay_fingerprint`) and explanatory docstring. Both policies passed
their initial/second Library launches and Source browsing; the reserve Library
capture was inspected. Six ARM admission/build-plan controls also pass in
`target/reserve-admission-arm02-painted.log`.

## Memory04: eager OOM reproduced; reserve workload unqualified

Spark1 isolated root is
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/`.
Matched 8GiB/one-vCPU KVM, legacy idle, normal copied backend/frontend and
1920×1080 workflows use exact d931 eager and explicit a809 reserve candidates
documented in `toolchains/cxx/libc-rpmalloc/README.md`. No RAM increase, combined
presentation candidate, theme/stability acceptance or default promotion applies.

Both images share source-manifest SHA256
`f5568a3f6ab85345d09100fd9f0b49028e3fa2b3eb5b3a7c21d9ef11e84f4e28`.
Frozen eager/reserve invocations under `target/xtask/logs/` are respectively
`run-1793481245476430840-1947512` and `run-1793481286991533882-1950742`;
kernel SHA256 respectively
`37a40af6252578f6516834d2dc089b36142d43ba2b90c2776e0f81f9cac4d08f` and
`bbc004e68f60a16c90e7e00742e47318efa14ddd2552e01d413afa9506999588`.
Images remain in `target/memory01/build-{eager,reserve}/image.json`.

| Frozen policy | Actual outcome |
|---|---|
| Eager04 | First six stages through text edit pass; audio opening reproduces 65,536-page, 256MiB-aligned backing OOM, then ByteStringImpl slot verification abort. Seven live native views plus ordinary browser1 reproduce eight live app views. |
| Reserve04 | First five stages through PNG pass; text remains visibly “Loading editor…” and later physical launcher actions time out. No recorded OOM/fatal, but no workload closure. |

The eager error is an allocator backing request, not proof of a 256MiB string.
The pinned allocator maps 256MiB class spans; reserve/commit changes physical
commitment while retaining virtual span geometry. It does not add partial
decommit; retained caches and later capacity remain limitations. The reserve
stall's cause is unresolved. Parent owns GC/root classification diagnosis.
Whole-run QEMU peak RSS was 8,201,240,576 versus 2,101,047,296 bytes, but different
completed stages and the reserve stall prevent a workload performance claim.

`target/memory04/comparison.json` authenticates equal source manifests, executed
helpers, backend and frontend bytes. Raw serial, actions, all captures, process
samples, fixture/clock provenance, executed helper sources and teardown receipts
remain alongside it. Both QMP quit acknowledgments/exit0 and owned-service
termination pass. A bounded three-second second-client greeting timeout is
retained in `reserve-qmp-diagnostic.jsonl`; it obtained no registers and was not
retried. No automatic guest rerun follows this failure.

Earlier failures remain: memory01 both display preflights; memory02 eager OOM
and reserve host TCP TIME_WAIT admission failure; memory03 reserve first-click
startup confound. Memory03 later PNG/text/audio observations do not repair that
confound. Memory04 used fresh fixtures/rundirs and the same strict painted-shell
gate for both images, waiting for owned TCP retirement before each launch.
Reproduce preparation/build/run with the existing ARM runner commands in
README, explicit candidate/store from the allocator recipe, two build jobs and
fresh output. The exact executed orchestration is retained as
`target/run_memory04.py`; offline receipt reduction is
`target/summarize_memory04.py` (`comparison-replay.log`).

Future failed ARM flows now request `info registers` once through the existing
owned Session QMP peer after sampling and before teardown. A three-second
elapsed deadline supplements the I/O timeout: continuing QMP events or partial
bytes cannot renew it. The helper refuses an already-owned host alarm or a
non-main-thread caller before QMP I/O. Successful calls restore the prior signal
handler and socket timeout; failures retain errors in `vm/failure-registers.json`.
A failed buffered reader is shut down and retired rather than reused, and
cleanup still reaps only its owned process. Thirteen Spark1 controls pass in
`target/arm-owner-deadline-green02.log`, covering real event streams, drip-fed
and silent partial replies, alarm ownership/restoration and poisoned-reader
cleanup. The actual red controls exceeded six seconds for both continuing
traffic cases; `target/arm-owner-deadline-red01.log` and its source copies are
retained. Exact red/green source hashes are in
`target/arm-owner-deadline-receipt01.json`; the earlier nine-test checkpoint
remains in `target/arm-owner-diagnostic02.log`.
This is transport/component verification; no new guest or memory04 registers
were obtained, and no stall cause is established.

The baseline establishes real failures and a repeatable remote workflow; it
does not qualify the OS as complete. ARM execution belongs to the Sparks and
x86 execution to `mind`. No guest or test executable ran on the personal
desktop. Historical x86 evidence on Sparks was retained, with current x86
execution moved to mind.

## Frozen full runs

Both runs used KVM, one guest CPU, 8 GiB guest RAM and **proved 1920×1080**
scanout/public shell viewport. Both used the same copied normal application
frontend/backend source and dataset. Host services and the reference project
were left untouched. The exact launch, ELF loader/library closure, firmware,
QMP device inventory, sources, assets and input hashes accompany each run.

| Lane | Guest/native input | Outcome |
|---|---|---|
| Spark1 ARM `run02` | Kernel `d7e6ca83…`; original `osrasterinterface01@d9314e4d…`; existing verbose DesktopMedia profile | First five stages passed, then allocation failure and C++ VERIFY; failed stability baseline. |
| mind x86 `x86-baseline02` | Kernel `a8cfe8db…`; `native-capacity-x86-02@825f8ca0…`; normal local desktop profile | Seven raw stages passed; text/copy/browser/Google stages blocked. Some were proven driver/oracle errors, separately corrected. |

ARM retains its original native adapters, verbose diagnostics and existing
heap policy. x86 uses the reviewed native-capacity derivative, automatic
Library launch and local raster demand growth. These are **per-platform
observations, not a cross-ISA speed ranking**.

## Stability and resource findings

1. **P0 — ARM exhausts physical allocation capacity and aborts.** A 256 MiB
   aligned allocation returned `OutOfMemory`, followed by
   `AK/ByteStringImpl.cpp:52` VERIFY. Reported free pages represented 149.33 MiB;
   the largest free run represented 71.68 MiB. Total free space was already below
   the request, so fragmentation alone cannot explain it. The source of that
   large request and the lifecycle/commit policy need fixing before another
   full ARM replay. Raising the guest RAM or weakening the fatal check is not a
   fix. Earlier text and audio failures remain preserved; no audio media fetch
   or native consumer begin was observed in this run.
2. **P1 — the guest consumes approximately one CPU during normal interaction.**
   x86's 342.999 s accounting interval reports QEMU 100.00% and vCPU 99.08%.
   ARM's known-healthy initial-through-PNG interval reports QEMU 101.04% and
   vCPU 99.00% across 38.112 s of samples. QEMU can exceed 100% because emulator
   threads also execute. ARM's whole-run 43.33% includes post-fatal waiting and
   must not be presented as better idle efficiency. The baseline establishes
   saturation; it does not attribute all CPU to a particular timer or loop.
3. **P1 — window startup is slow and grows with the retained workload.** On
   x86 the second Library took 6.056 s, PNG opening 10.538 s and ordinary PNG
   reopening 12.567 s to the first qualified sample. Later Library actions took
   13–21 s. These are observed action-to-content upper bounds, with sparse
   sampling and physical key pacing included; they are not population p95s.
4. **Memory ownership/commit needs measurement before calling it a leak.**
   ARM QEMU RSS rose 2.795→6.103 GiB during the healthy portion and peaked 8.148 GiB
   before shutdown. x86 peak RSS was 3.501 GiB. Host RSS includes guest pages
   and QEMU overhead, not just live engine objects. Eight ARM app view IDs
   lacked close proof at the fatal boundary; that alone does not prove a leak.

The x86 run qualified physical movement/resizing/focus, independent populated
Libraries, PNG rotation/original-size/ordinary close-and-reopen, and the
unchanged complete audio waveform gate. The ARM run qualified the same first
five window/file stages before the later fatal failure. CJK, primary close,
video, a guest-hosted server and full application acceptance are outside these
claims. Input here uses QMP through the guest's physical keyboard/tablet device
path; it does not qualify local GTK mouse handling or host-window scaling.

## Measurement limits and tooling

Captures are at least one second apart. Timings identify the first qualified
paint, not its precise arrival. On x86, capture/parse wall time totalled 3.306 s
and qualification wall time 43.284 s. Proc sampling median read time was 0.321 ms,
maximum 92.996 ms, including host scheduling delay; JSON/file writes are excluded.
Future tooling optimization should reduce full-frame Python scans with bounded
ROI/efficient raster processing, preserving the same negative controls.

An accepted QMP command, ready marker, unchanged old frame, caret movement,
live process or clean host quit cannot override failed content or a guest fatal.
`report.py` independently derives fatal and partial-cleanup outcomes without
rewriting old results. In particular ARM's old raw cleanup `passed` is corrected
to blocked; host teardown succeeded but native teardown did not.

The current runner, display negotiation and guest KVM inputs are established.
The next production work should start with the allocation/commit failure,
then runnable/idle CPU attribution and window startup, using this workflow as
the before/after control rather than rebuilding the test infrastructure.

## Evidence and reproduction

Shared preparation and controls: [README.md](README.md). Goal and acceptance:
[GOAL.md](GOAL.md). Read-only reduction:

```sh
python3 -B tests/desktop-ux/report.py target/desktop-ux/RUN \
  --output target/desktop-ux/report-new
```

ARM raw evidence is on Spark1 at
`/home/crab/Projects/AluminOS-desktop-ux-arm-03/target/desktop-ux/run02`;
local exported raw data and derived report are under
`target/desktop-ux-arm-evidence/{run02,report02-derived}`. The fatal mapping is
`run02/fatal-summary.json`, healthy CPU interval `run02/known-healthy-metrics.json`.
Mind raw evidence is
`/home/crab/Projects/AluminOS-mind/target/desktop-ux/x86-baseline02`, exported
under `target/desktop-ux-mind-evidence/run02`. Its `executed/manifest.json`
binds the old helpers; later corrections do not replace those files.

Earlier calibration failures remain in ARM `run01` and mind `x86-baseline01`.
The final affected x86 subset used fresh writable data and the same frozen
kernel. It is archived on mind as `target/desktop-ux/x86-subset04` and locally
as `target/desktop-ux-mind-evidence/subset04`.

## Final affected subset: actual outcome

| Action | Observation | Claim |
|---|---|---|
| Controlled HTTPS browser | Fresh HTTP 200, new native view 7, exact page colors and independently inspected correct URL/document; 2.013 s sampled upper bound | Passed page loading/rendering; no claim that its textarea/button were exercised. |
| Plain text | Correct known 29-byte line, target-specific glyph fixture and fresh GET verified | Display passed by offline review. Edit/save was **not attempted**: a secondary generic paint crop missed the only line. |
| File paste | Native Copy accepted, CopyTarget GET 200 and visibly populated target; Ctrl+V sent, no file-job POST or copied bytes | Unresolved functional workflow failure. QMP acceptance alone does not prove key delivery or identify its cause. Move was not attempted. |
| Google | Driver could not identify the launcher URL field | Not navigated; no Google stability/network claim. |
| Native window cleanup | Safety guard refused uncertain window order after failed stages | Incomplete/unqualified, rather than an OS close-failure claim. |
| Host cleanup | QMP quit acknowledged, QEMU exited 0, owned backend/gateway gone | Passed owned-host teardown. |

No fatal marker was found in either x86 run. Subset accounting covered 180.180 s:
QEMU 100.28%, vCPU 99.41%, peak RSS 2.247 GiB. The failed text gate was fixed after
the run with a single-line/blank/offset regression; it was not rewritten into a
passing interaction and no extra guest was started. All earlier failures and
executed helper hashes remain intact.

The shared remote wrapper now dispatches x86 execution to mind and rejects
Spark overrides. ARM-hosted SDK **cross-compilation only** may remain on Spark2;
it executes no x86 guest or test. The Mind baseline owns its private portable
QEMU closure and exact toolchain. General wrapper dispatch controls do not
claim qualification of every legacy xtask profile on the new host.

Final checks passed: 21 shared oracle controls on mind, 20 plus the x86-only skip
on Spark3; three routing controls with a rejected Spark-routing mutation; three
report controls on both remote architectures; and the source architecture/
unsafe-budget policy. Current helper pins include the later source-only text
fix, while the old executed helpers remain with each raw run. Read-only x86
reports are under `target/desktop-ux-mind-evidence/derived-report01/`; final
control logs/receipts are under `target/desktop-ux-mind-evidence/runner-checks/`.
