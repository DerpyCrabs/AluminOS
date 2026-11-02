# Shared desktop UX baseline

Measured findings, limitations and next fixes: [RESULTS.md](RESULTS.md).

`flow.py` drives ordinary desktop applications through the owned guest's QMP
tablet and keyboard. The common workload opens a populated Library and another
explorer, browses Source, drags/resizes a window and changes focus, opens/rotates/
restores/reopens the PNG, attempts text editing and an exact save, attempts audio
output and clipboard copy/move, opens a controlled HTTPS document, then attempts
Google separately and closes known windows. Each stage records its own outcome;
blocked and skipped stages do not count as passes.

The normal frontend assets and native backend source are copied unchanged into
an isolated runner directory. The fixture contains `Source/payload.txt`,
`CopyTarget/keep.txt`, `MoveTarget/keep.txt`, `arm-notes.txt`, the four-quadrant
320×180 `arm-colors.png`, and a four-second stereo `arm-tone.wav`. Preparation
adds `fixtures/browser.html` as one standalone document under `assets/`; it does
not inject diagnostic code into the application. The backend and TLS gateway
are host processes owned by the runner. The user's server on port3001 and the
reference checkout remain untouched.

## CPU topology

The ordinary desktop image includes SMP on both architectures. QEMU defaults to
four vCPUs. Both `run_x86.py` and `arm.py run` accept `--cpus 1` for the single-CPU
regression check; reuse the exact same image and fixture, with a fresh output
path. `scripts/run-local-desktop.py` has the same default and override.
The build continues through `scripts/remote.sh`; there is no separate UP image.

Each run saves `topology.json` after matching QEMU CPU indices against the guest's
completed `SMP ONLINE` count and mask. ARM CPU sampling includes every vCPU thread.
Both adapters accept `--stages userflow,menus,compositor-progress,audio`; initial
readiness and cleanup remain mandatory. PCM qualification explicitly clicks Play
in the admitted audio window and checks the complete source waveform/retirement.
Audio completion does not claim a visual content-revision latency.

Desktop device callbacks and ordinary foreign pthreads retain CPU0 affinity.
Native HTTP work uses CPU2 when available and CPU0 with one vCPU. Four online
CPUs do not imply four-way JavaScript execution or fourfold application startup
speed. Browser/window execution isolation remains a separate scheduling concern.

## Preparation and execution

Run ARM tests and guests on Sparks. Run x86 tests and guests on mind. Do not run
test binaries, expected-failure baselines or guests on the personal desktop.
Create fresh fixture/run directories and retain earlier attempts.

Place the copied backend outside another Cargo workspace so the manifest needs
no modification. On Sparks, build with the installed pinned toolchain and its
unchanged Cargo.lock: `cargo +nightly-2026-10-26 build --release --locked -j2`.
Mind uses the copied private toolchain directly, without a rustup alias:

```sh
cd /home/crab/Projects/AluminOS-mind-backend-source
ux_lane=/home/crab/Projects/AluminOS-mind
PATH="$ux_lane/target/rust-nightly-2026-10-26/bin:$PATH" \
RUSTC="$ux_lane/target/rust-nightly-2026-10-26/bin/rustc" \
RUSTDOC="$ux_lane/target/rust-nightly-2026-10-26/bin/rustdoc" \
CARGO_HOME="$ux_lane/target/cargo-home" \
"$ux_lane/target/rust-nightly-2026-10-26/bin/cargo" build \
  --release --locked -j2 --target-dir "$ux_lane/target/backend-build/target"
```

`toolchain-manifest.json` and the backend build log retain the exact private
compiler hashes. Then prepare a new owned fixture:

```sh
python3 -B tests/desktop-ux/flow.py prepare-backend \
  --backend /owned/backend-build/release/derp-media-server \
  --frontend /owned/backend-source/dist/client \
  --output target/desktop-ux/fixture-new --port 32500
```

Preparation writes config, immutable asset/input hashes and the backend command;
it starts no process. `arm.py` and `run_x86.py` own backend/gateway/VM lifetime and
cleanup. Both adapters implement `call`, `serial`, `requests`, `capture`, `alive`
and `monotonic_ns`. Pass an explicit existing regular HTTP log file. Captures
are absolute PPM paths inside that owned run.

The shared Python API is:

```python
run(session, library, origin, output)
run(session, library, origin, output,
    stages='text,clipboard,browser,google')
```

The affected subset always includes initial Library readiness and cleanup.
`workload-plan.json` lists selected and skipped stages. The equivalent CLI uses
`flow.py run --session SESSION.json --library LIBRARY --origin ORIGIN
--output OUTPUT --stages text,clipboard,browser,google`. Session JSON contains
`target`, `run`, `qmp`, `serial`, and `http_log`, with PID/owner metadata supplied
by the adapter. Attach only to a session whose owner has delegated input.

The archived ARM run02 used the Spark1 deployment:

```sh
cd /home/crab/Projects/AluminOS-desktop-ux-arm-03
python3 -B tests/desktop-ux/arm.py run \
  --image target/desktop-ux/build02/image.json \
  --backend target/desktop-ux/backend01 \
  --runtime target/desktop-ux/runtime01 --output target/desktop-ux/run02
```

The archived affected x86 subset used the frozen04 deployment on mind:

```sh
cd /home/crab/Projects/AluminOS-mind
python3 -B tests/desktop-ux/flow.py prepare-backend \
  --backend target/backend-build/target/release/derp-media-server \
  --frontend /home/crab/Projects/AluminOS-mind-backend-source/dist/client \
  --output target/fixture-x86-subset04 --port 32500
python3 -B tests/desktop-ux/run_x86.py \
  --image target/desktop-ux/image01 --fixture target/fixture-x86-subset04 \
  --bundle target/qemu-bundle --output target/desktop-ux/x86-subset04 \
  --stages text,clipboard,browser,google
```

These names identify existing archives; a replay requires fresh fixture/output
names. Preserve the wrapper's authenticated helper pins. Its executed04 snapshot
is retained under `x86-subset04/executed/`; exact historical reproduction uses
those helpers in their source-relative paths in an isolated checkout. The
current runner pins the later source-only plaintext corrections, verified by
remote controls without another guest run. Those pins are not guest-qualified
by subset04.

## Evidence and controls

`result.json` retains stage outcomes and measured window identities/geometry.
`actions.jsonl` records each instrumented action at send and completion/failure,
so a later blocked focus or close cannot erase an earlier completed drag or
render. QMP acceptance, optional target-specific guest ACK, HTTP progress,
qualified pixels and exact host file bytes are distinct evidence.

Captures are spaced at least one second apart. Content latency is the host
monotonic upper bound at the first qualified sample; it has sampling uncertainty
and includes the stated physical key pacing. Capture/parse and qualification
costs are recorded separately. Existing verbose body/ACK proofs are optional
additional checks. Normal runs report unavailable ACKs as null. ARM's existing
verbose profile and x86's normal profile must be identified in comparisons.
Actual output mode requires the display helper's PPM geometry, fresh native
output-mode record and shell Page2 viewport; requested QEMU geometry alone is
insufficient.

Pure controls run remotely with
`python3 -B -m unittest discover -s tests/desktop-ux -p test_oracle.py -v`.

The source-only clipboard listing followup uses `test_listing_ready.py`.
Its portable controls reject stale/modal/mismatched body or overlay, incomplete
Escape handling, missing rows and ambiguous row geometry. To execute the exact
corrected03 normal068/modal070 regression too, set
`ALUMINOS_CLIPBOARD_CAPTURE_ROOT` to that run's retained `reserve/vm` directory
and run the same unittest discovery with `-p test_listing_ready.py`. This checks
actual capture/serial/QMP hashes and earlier/later Escape boundaries; it does
not rerun a guest. Raw Spark1 logs/source and read-only Google-close retirement
classification live in `target/clipboard-readiness01/`. Current rendered
functional acceptance remains open; see [Memory06](MEMORY06.md).

`python3 -B tests/desktop-ux/test_listing_navigation.py` runs five focused
response-observation controls. The navigation and root-reopen gates reject the
capture during which a response first becomes visible, then require a later
capture start after the latched HOST observation time. Exact response identity
and observation time are retained even on timeout. Source-only followup logs
are in Spark1's `target/clipboard-navigation02/`; this does not qualify a guest.

On mind set `ALUMINOS_UX_X86_FIXTURE_TESTS=1` to include the x86 raster fixture.
Run `test_x86.py` and `test_remote_dispatch.py` only on mind; `test_arm.py` only
on a Spark. `test_metrics.py`, `test_display.py` and `test_report.py` are shared
remote controls. Use the same discovery command with the corresponding pattern.
Controls reject wrong windows, stale frames, missing required ACKs, invalid
latest proofs, caret-only changes, hidden focus targets, incorrect geometry and
guest assertion failures. The x86 text fixture has separate provenance in
`fixtures/x86-text-glyphs.json`; its known text, owned host bytes and fresh HTTP
response were independently checked. ARM's existing glyph golden is preserved.
Both fixtures reject blank, shifted and pixel-mutated content.

The complete audio waveform check remains
`tests/desktop-media/audio_oracle.py::check_wave`. The helper parses the actual
WAV format and preserves/finalizes an owned live-prefix copy for that check.
A valid header, HTTP metadata, a Pause icon or a nonzero sample alone does not
qualify complete audio output. Google is an external-network scenario and
requires separate page-identity review; the normal profile exposes no per-URL
response identity.

## Retained tooling corrections

| Evidence | Correction |
| --- | --- |
| ARM `run01/vm/session.json` referenced a nonexistent HTTP log | Fail fast on a missing/nonregular configured log; pass the actual gateway log. |
| x86 run01 drag/resize/original focus succeeded; moved icon was occluded on refocus | Choose a measured visible application-title slice outside the close control; browser focus remains window-mark-only. |
| Normal frontend has no old private Ctrl+W/closed-history shortcut hooks | Close through the real window chrome and reopen PNG through its ordinary filename; do not claim closed-history restoration. |
| ARM run02 text visibly matched the unchanged glyph golden at body+12,+52 | Correct the current embedded header/padding translation. Use a separately reviewed x86 raster fixture rather than sharing the ARM byte hash. |
| x86 subset04 matched the glyph golden and fresh text GET, but the generic rich-body crop started below the only line | Qualify plaintext through its exact glyph region and optional native attestation. A save additionally requires exact host bytes, a fresh POST and at least128 changed pixels inside the editor-text region, excluding toolbar/caret-only changes. This correction is source-only. |
| x86 run02 CopyTarget was selected and no CopyTarget GET occurred | Ordinary Escape clears explorer selection after Copy/Cut before destination navigation; clipboard ownership is retained. |
| x86 run02 controlled document rendered, but its address field split the blue title into two12px bands | Recognize the matched native title edges and combined36px height; keep exact document-color checks. |
| ARM run02 logged allocation failure followed by `VERIFICATION FAILED` | Recognize the fatal assertion, without treating allocation failure alone as fatal. Derive an overall failure and partial-cleanup verdict without rewriting raw results. |
| Memory05's launcher154 visibly contained the previous URL, but text divided its background into groups shorter than20 rows | Measure the unique closed input outline and exact padding/background inside the current launcher. Preserve exact palette and region checks; never clear or change the URL before locating it. |

The filled-field correction is source-only. Eight focused Spark1 executions
pass, including the exact retained 1920×1080 capture with pinned old-oracle
rejection and new bounds `(41,379,245,37)`. Blank, ambiguous, wrong-region,
missing-launcher, wrong-palette and broken-outline controls reject. The small
native field crop in `fixtures/launcher-filled-url.*` is consumed by the portable
tests; it is not a new guest result. Run `python3 -B tests/desktop-ux/test_launcher_locator.py`.
To include the retained full-frame regression, set `ALUMINOS_LAUNCHER_CAPTURE`
to Memory05 reserve's `vm/flow/launcher-154.ppm` and
`ALUMINOS_LAUNCHER_OLD_ORACLE` to its frozen source's `tests/desktop-ux/oracle.py`.
Raw old-red/new-green logs and source/capture hashes remain in Spark1's
`AluminOS-perf-20261031-t3-e47bbcd0/target/launcher-locator01/receipt02.json`.
No flow, Apps, OS, assets or guest changes accompany this correction. Memory05's
Google stage remains blocked and the complete pair remains unqualified.

Historical run archives remain on Spark1 at
`/home/crab/Projects/AluminOS-desktop-ux-arm-03/target/desktop-ux/run01` and `run02`,
and on mind at
`/home/crab/Projects/AluminOS-mind/target/desktop-ux/x86-baseline01` and
`x86-baseline02`. The exported mind evidence is under
`target/desktop-ux-mind-evidence/`. ARM run02's derived fatal classification is
`target/desktop-ux-common/arm02-derived-classification04.json`; raw JSON is
unchanged. Backend source/fixture manifests and smoke/cleanup evidence are under
`target/desktop-ux-common/`. Final measured results and priorities are in
[RESULTS.md](RESULTS.md), separate from these tooling corrections.

## Guest events and the repeated application/directory/image flow

`run_x86.py --stages userflow` uses the same runner and ordinary QMP input:
three rounds of a new Library, Source, Home, CopyTarget, Home, and PNG open.
It reuses the prepared backend/library and closes each round's windows.
Run x86 guests only on mind, ARM guests on Sparks; the personal desktop is not
part of this test.

The browser kernel exports a fixed 4096-entry (229424-byte) observation ring.
Events contain guest monotonic timestamps, sequence, kind, view, operation and
numeric detail. Writers allocate nothing, do no I/O, and drop on contention
instead of waiting. `trace_reader.py` reads it through QMP `pmemsave`, without
stop/cont. During a measured action the host polls every 100 ms; source
timestamps are independent of that interval. Raw snapshots, decoded events and
read checkpoints are retained under the run's `vm/flow/trace/`.

The optional `derpDesktop.trace` bridge connects the normal frontend's directory
and image controllers to the ring (`derp-media-server/src/desktop/native-trace.ts`).
It records start, model-ready, error and cancellation; ordinary clients without
that bridge have no observer timer or event allocation. Path hashes are numeric
correlation keys, not private or collision-free path identities.

The model-ready sequence is captured at display-list submission and carried
through the real renderer queue to that frame's synchronous framebuffer
publication. `input_to_scanout_ms` matches operation, view and watermark; an
older queued frame cannot complete it. One immediate screenshot checks the
content after publication. If that first check fails, the measurement fails
rather than accepting a later screenshot. Missing/overwritten records, dropped
events and missing correlation also invalidate the measurement. No guest/host
clock subtraction is used. `input_to_visible_ms` remains null: framebuffer
publication does not measure a physical monitor's refresh.

The normal shell build compiles the instrumented RenderingThread object before
the immutable engine archives, preserving the existing handoff repair and
public engine ABI. There is no additional build or runtime mode.

On mind, reusing the retained authenticated image and prepared fixture:

```sh
python3 -B tests/desktop-ux/run_x86.py \
  --image target/desktop-flow/image-trace03 \
  --fixture target/desktop-flow/fixture02 \
  --bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle \
  --output target/desktop-flow/<new-run> --stages userflow
```

`userflow-summary.json` is written automatically. `scanout_groups` contains the
primary guest latency statistics; `groups` retains screenshot upper bounds.
Incomplete flows exit nonzero. Offline reduction:
`python3 -B tests/desktop-ux/userflow.py target/desktop-flow/<run>`.

Validated 2026-11-01: `trace05` passed all 18 measured actions in three rounds,
including the strict first-capture rule. Median input-to-framebuffer: Library
3089 ms, Source 139 ms, CopyTarget 134 ms, cached Home 92 ms, PNG 4173 ms.
These are diagnostic baselines, not a demonstrated OS speedup or ARM comparison.
The predecessor `trace04` had 315 ring reads at median 1.09 ms QMP time (373 ms
total), no drops; this excludes host decoding and is not an observer-on/off test.
Native ring-only append microbenchmarks excluded guest clock/FFI costs (39.7 ns
on mind, 3.1 ns on Spark2).

Verification: desktop harness suite 204 tests (4 unrelated skips), followed by
focused strict-capture/admission regressions; architecture/native contract
checks; ARM/x86 renderer compilation and input-freezing checks; frontend unit
tests and lint. The production compositor regression ran on mind and Spark2
with delayed callbacks; a deliberately wrong late-watermark variant must fail.
The final live desktop flow ran on mind. Regressions on a runner:
`python3 -B -m unittest discover -s tests/desktop-ux -p 'test_*.py'`.

Raw evidence, including failed attempts, remains under ignored
`artifacts/desktop-flow/` locally and
`mind:/home/crab/Projects/AluminOS-build/target/desktop-flow/`.
Raw ring binaries for trace04/05 remain on mind; local copies contain events,
checkpoints, logs and screenshots. `image-trace03` retains the image manifest.
`frontend-source` on mind is the production frontend plus the same observation
hooks; `frontend-working` validates the edited frontend tree. Earlier
baseline01, userflow01/02 and trace01/02/03 are retained. The SIGTERM-ended perf
capture in trace02 is partial exploratory evidence only.

### Desktop latency optimization, 2026-11-01

The matched x86 KVM userflow on mind found substantial overhead at native
boundaries, rather than a slow backend (its headers generally took 1–3 ms).
The normal process now uses:

- An installed CPU-local TSC_AUX identity instead of CPUID on each foreign entry.
  RDTSCP is admitted at installation; unsupported CPUs retain CPUID. AP admission
  clears the bootstrap token. IRQ, poison and owner checks remain in force.
- Memory-decode admission retained by the exclusive PCI function claim. Hardware
  command readback remains at enable/transfer; BAR operations check the live
  claim, borrow, mapping and extent without another config-space MMIO read.
- The existing exact TickScale conversion and read-only counter capability on
  ordinary x86, avoiding a mutable Host transaction for every clock read.
- One rendering clock for native ShellView windows, including reentrant close
  and reopen, rather than one global rendering request timer per window.
- A single binding-name index during LibJS module export validation. The normal
  authenticated build replaces Parser.o; its regression executes the production
  loop and rejects the old quadratic traversal while checking error order,
  aliases, repeated declarations and separate modules.

Three-round measurements (guest input to the first correlated framebuffer
publication, milliseconds; each captured frame also passes the visual oracle):

| Action | Baseline `trace05` median | `optimized-final01` median | Candidate range |
| --- | ---: | ---: | ---: |
| Open Library | 3089 | 1185 | 1177–1261 |
| Open image | 4173 | 1457 | 1420–1511 |
| Enter Source | 139 | 167 | 165–167 |
| Enter CopyTarget | 134 | 159 | 151–162 |
| Return Home | 92 | 94 | 87–142 |

Opening windows improved substantially; directory transitions did **not** get
faster. These are small samples, not p95 estimates or physical display latency.
The final run has no perf sampler and passes all 18 actions. The render-pulse
regression also checks reentrant removal and idempotent retirement.

Discarded trials remain archived: lazy frontend routes (`lazy01`, `lazy02`)
slowed window startup; module var-name deduplication (`module01`) gave no clear
flow improvement; RDPID (`rdpid01`) and TCP Nagle/ACK changes (`network01`,
`pulse01`) gave no durable additional benefit. No alternative runtime modes or
frontend changes from those trials remain. The TCP patch is retained only in
ignored `artifacts/desktop-flow/tcp-low-latency.patch`.

Raw images, first-frame screenshots, trace snapshots/events, request logs and
reports remain at `mind:~/Projects/AluminOS-build/target/desktop-flow/`.
Local summaries and build/test transcripts are under ignored
`artifacts/desktop-flow/`; failed builds and runs are retained too.
`identity01/userflow-replay-input-boundary.json` is an explicit offline replay:
the initial reducer wrongly rejected a previous frame between checkpoint and
input. The fixed reducer excludes events preceding input and cannot accept an
operation that started before it; the original failed report remains unchanged.

Reproduce with the normal authenticated remote build and the frozen image:

```sh
scripts/remote.sh build --target x86_64 --case browser-desktop-media
# On mind, using the already authenticated image and immutable backend fixture:
python3 -B tests/desktop-ux/run_x86.py \
  --image target/desktop-flow/image-optimized-final01 \
  --fixture target/desktop-flow/fixture02 \
  --output target/desktop-flow/recheck-optimized \
  --bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle --stages userflow
```

Keep the explicit candidate/compiler/assets environment from the image's build
receipt; this command does not select a different browser archive implicitly.
The x86 SMP runtime validator passes on Spark2; the changed shell/parser also
compile with the pinned ARM SDK. ARM userflow latency has not been measured here.

Validation: 218 platform tests passed (one unrelated ignored), 26 foreign-context
checks passed, 211 desktop-UX checks passed (five environment-specific skips),
and the pinned SDK module-validation test passed separately, including its
quadratic mutant. TickScale matches the wide-integer oracle on boundary cases,
1,000,000 random pairs and the mind counter frequency (3,686,400,000 Hz).

The shared rendering clock is **not** a slow-window isolation guarantee. It only
coalesces rendering opportunities; it does not wait for all windows. The measured
x86 path still copies/presents synchronously on the browser owner, and the
scheduler is cooperative. Native surfaces already have explicit write/finish/
reader ownership, but no asynchronous GPU acquire/release timeline is provided
by this change. Independent presentation needs a latest-ready frame per window,
nonblocking compositor selection at the output deadline and buffer release after
its final reader. CPU fairness additionally requires independently schedulable
engine work; fences alone cannot make a long JS/layout/raster task yield.
The `window-progress` workload below now reproduces execution starvation.
Input-to-scanout isolation remains a separate acceptance requirement.

### Independent windows: failing execution regression

`window-progress` opens two ordinary Library windows and moves the active one
beside its peer so both are visible. A fixture-only script provides continuous
`requestAnimationFrame` observations and finite 600 ms F8 (JS) / F9 (forced
style/layout) workloads. Execution observations use distinct trace kinds 15–17;
they cannot advance the model revision or satisfy a directory/image oracle.
No production frontend, live desktop or VM is modified. This is a test workload
in the existing runner, not another OS execution mode.

The oracle requires the peer to be alive before and after the workload, make
progress during it, and have no interval longer than 100 ms without progress.
Missing/duplicated/lost records fail admission. Screenshot intervals do not enter
the measurement. These are execution timestamps, **not scanout latency**.

Baseline on mind, `target/desktop-flow/window-progress-baseline04`: JS blocks the
peer for 599.960 ms; forced layout blocks it for 600.212 ms. Neither interval has
a single peer callback. Both regressions fail against the current architecture;
there is no expected-failure switch or weakened threshold. The two-window
rendered result was inspected. The first three diagnostic runs are retained,
including a rejected marker scheme, an occluded-title failure and the initial
overlapping-window measurement.

Reproduce on mind after building/freezing the ordinary instrumented image:

```sh
python3 -B tests/desktop-ux/window_progress.py \
  target/desktop-flow/fixture02 target/desktop-flow/fixture-window-progress03
python3 -B tests/desktop-ux/run_x86.py \
  --image target/desktop-flow/image-window-progress01 \
  --fixture target/desktop-flow/fixture-window-progress03 \
  --output target/desktop-flow/window-progress-new \
  --bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle \
  --stages window-progress
```

Use fresh output paths; reuse an already prepared fixture without preparing it
again. The current expected command exit is nonzero. Inspect
`vm/flow/window-progress.json`, `result.json`, `trace/events.jsonl`,
`trace/reads.jsonl` and the retained `trace/ring-*.bin` before rerunning.
Local summaries/images are under ignored `artifacts/window-progress/`; complete
raw VM evidence and frozen images remain on mind/Spark2 under `target/`.

Ten focused harness checks pass; the desktop-UX suite before the last two
fixture-admission checks ran 219 tests (214 passed, five environment skips).
Two browser-surface tests pass, including a new held-writer/retained-front case:
another window completes 32 write/publish/read cycles, and a cropped retained
reader still prevents premature reuse of the first window's buffer.

### Architecture contract and implementation prerequisites

**Status: scheduler preemption and retained frame transactions implemented;
independent engines and compositor scheduling remain unfinished.** The chosen target remains one process
and one shared address space. No window gets a process, page-table sandbox or
copied message transport.

System applications (including Derp and Media Server) may share one engine and
event loop. Browser tabs must have independent execution contexts; the compositor
must remain independent of all script/layout execution. `window-progress` now
opens two ordinary browser pages without native application bindings. Standard
`performance.mark` entries identify work and peer callbacks; acceptance also
requires correlated peer frames to reach scanout during the work interval.
Callbacks alone cannot pass it. On mind, `browser-progress-red01` reproduces
approximately 600 ms of both JS and layout work with zero peer callbacks and
zero peer frames. This remains a failing acceptance test, not a completed fix.

Each independent browser context needs an engine execution context:
its own scheduler task/stack, VM, GC heap, event queue, timers and retirement
state. Related DOM windows that synchronously access each other must remain in
the same engine context. Native services, executable code, immutable resources
and pixel allocations remain shared. Cross-context commands carry identities,
owned native values and immutable buffer references, never foreign JS/GC roots.
Shared cookies/storage/feed state belongs to synchronized native services;
mutating the existing C++ profile objects concurrently is not admissible.

The pinned SDK has concrete single-engine dependencies that must move together:

- `LibWeb/Bindings/MainThreadVM.cpp`: process-global `s_main_thread_vm`.
- `LibGC/Heap.cpp`: upstream process-global `s_the`; the normal build now uses
  a thread-local current heap and explicitly owned allocator lifetimes.
- `AluminOSBrowser/CoreLoop.cpp`: one installed loop/manager; every callback and
  timer is sent to the fixed browser owner.
- `Embedding.cpp`: global roots, pending keys and retirement bookkeeping.
- `browser_owner.rs`: fixed task assertions and owner-only `RefCell<State>`,
  including desktop/display state. A producer cannot simply call it from a worker.

Changing only those globals to TLS is insufficient: audit interned strings,
resource caches, plugin registration, stack-root scanning and callback teardown.
GC roots must be collected only by their owning heap, including when another
engine task is paused. Keep owner assertions; replace the fixed singleton owner
with an authenticated engine identity rather than relaxing the checks.

The compositor needs its own execution context and ownership of desktop/display
state. Rendering threads publish immutable completed buffers directly to it;
presentation must not return through an engine's JS event queue. Each window has
a bounded latest-ready slot plus the frame currently being read. At an output
deadline, select ready frames independently and retain the previous frame for
late windows. Superseded unpublished frames are released without composition.
Reconfiguration/close increments a generation: late submissions from a retired
generation cannot resurrect a window or replace new backing stores.

For the current CPU renderer, finishing the exclusive write lease and publishing
an immutable `Image` provides readiness through release/acquire synchronization.
Actual last-reader retirement provides buffer release; a paint callback ACK does
not. Preserve the tested `SurfacePool` exclusion rather than adding fake GPU
fences. Route x86 and ARM through this same ownership contract. GPU timeline
fences belong at a future GPU producer boundary, not in the CPU test harness.

Separate tasks alone do not solve the failing tests. Interrupt-return tails now
preserve asynchronous integer and baseline FP/SIMD state on each task's stack,
then reschedule through the fixed-home scheduler. IRQ handlers never call Rust
scheduling code. Native `smp-runtime` checks on both x86 and ARM passed with a
non-yielding assembly task and a same-CPU peer that deliberately overwrites
caller-saved integer/vector registers (also x87 on x86). Complete raw runs:

- Spark2 `target/xtask/logs/run-1793558955265161819-3808/` (x86).
- Spark2 `target/xtask/logs/run-1793559000833841198-12694/` (ARM).
- Mind `target/desktop-flow/preemption-userflow01/` (18 existing userflow actions).
- Local ignored `artifacts/window-execution/` retains command transcripts.

This does not qualify concurrent Ladybird engines. Upstream
`GC_DEFINE_ALLOCATOR` owns process-global mutable block lists per cell type.
The normal build now treats those allocators as descriptors and routes allocations
to per-heap mutable allocators, unlinked and destroyed after final collection.
Shared `AK::RefCounted`/interned-string state still needs an audit and coherent
recompilation. A successful single-engine userflow is not evidence of
cross-engine GC or reference-count safety. Bounded non-preemptible sections,
including heap/Host locks, remain part of that audit.

The desktop now publishes shell raster, window geometry, input regions and
semantic controls as one retained frame transaction. The actual display-list
queue owns its layout/configure capture through recording, cached replay and
callback cancellation. Capture metadata never pins producer pixel buffers.
A newer body can advance at the published position without waiting for shell
raster; incompatible resize generations are rejected. Output reflow retains
old complete windows until each producer supplies its negotiated extent.
Input is stamped with the displayed configure generation and stale positional
commands cannot target a newly configured document.

The guest emits complete layout transactions only after scanout (events 18–21).
The harness uses these for control targeting and geometry/focus measurements;
screenshots verify rendered content, not timing. `shell_frame.rs` covers delayed
raster, buffer release, cancellation, unchanged-layout damage, configure input
and superseded output reflow. `test_frame_layout.py` rejects partial transactions.

Full x86 sequence `launcher,geometry,output,browser,userflow` passes on mind
with all seven stages and correlated measurements in
`target/desktop-flow/frame-reflow17`. The output stage checks 800×600, 1280×720
and restoration to 1920×1080. Its prior failure is preserved in `frame-reflow13`;
accepted unchanged viewport negotiations now explicitly re-record a capture
after the new configure generation is installed, including the primary view.
`test_configure.py` exercises this production callback and a missing-recording
negative control. The harness exits unsuccessfully if any selected stage fails.
The Python suite ran 229 tests (224 passed, five environment skips); desktop
Rust tests and the x86 architecture source-policy check passed. Native C++
compilation also passed for ARM; this is not an ARM VM qualification.
Earlier close failures remain archived under `frame-final05`, `frame-gc08` and
`frame-stack09`. They exposed conservative stack retention at the outer event
loop boundary. Boundary collection now declares the absence of native stack
roots, asserts an empty JS execution stack, and preserves registered roots and
conservative heap vectors. This declaration is consumed during root gathering;
in-engine and post-GC collections retain ordinary stack scanning. The register
snapshot is value-initialized because libc does not fill every `jmp_buf` byte.
`test_gc_roots.py` exercises partial libc writes, deferred collections, distinct
heaps and restoration of scanning before post-GC work. This is not evidence of
independent heaps running concurrently.

The additional real LibGC test on Spark executes eight concurrent collectors,
20 heap lifetimes per thread and 1,024,000 transient cells. Explicit roots survive
collections; unrooted cells are reclaimed on their owning thread. Reverting
either the current-heap ownership or allocator ownership fails its respective
assertion. Reproduce with `python3 tests/engine-contexts/run_collector.py SDK`;
retained run: Spark `target/engine-context-tests/collector-s97bqyr1/`. The smaller
`test_heap_allocators.py` also covers allocator retirement and negative controls.
These tests qualify GC ownership only, not concurrent LibWeb engines.
The existing complete x86 userflow passes with this allocator change in mind
`target/desktop-flow/engine-heap03/`. Current-phase command transcripts, including
failed test builds/runs, are retained locally in `artifacts/engine-contexts/`.

Reserving one CPU per window would fail when there
are more windows than CPUs and is not the selected design. The compositor must
never wait for application work or invoke JS while holding its state.

Completion requires the same failing JS/layout cases to pass on one vCPU and
with more active windows than vCPUs, plus a stalled-raster case, peer input-to-
scanout timings, close/resize with late publications, bounded frame retention,
and independent GC under allocation pressure. The existing userflow must also
remain correct. Neither native buffer ownership tests nor compilation alone
prove these guarantees.

### Independent native compositor

Window placement, stacking, clipping and retained scene ownership now live in
one compositor scene. A dedicated fixed-home thread polls input and consumes
one latest-frame slot per producer; neither moving a window nor publishing a
completed raster calls JS. Rendering workers transfer owned pixels/leases
straight to these slots. Decoration pages use window-local coordinates and
share the existing engine. The frontend no longer moves or clips windows.
Pixels, action regions and their viewport generation are published together;
old configure/input submissions cannot target a newly resized document.

The compositor uses the interrupt-return scheduler tails on x86 and ARM.
The same-CPU non-yielding register-preservation probes passed in Spark runs
`run-1793558955265161819-3808` (x86) and `run-1793559000833841198-12694` (ARM).
GC/DOM still execute on their shared owner: independent browser/tab execution
and promotion of application context menus to parent-anchored surfaces remain
separate unfinished work. This implementation does not claim those guarantees.

Mind `target/desktop-flow/surfaces09/` passed the complete eight-stage scenario,
including native drag/resize, output reflow, browsing, directory/image actions,
closing and `compositor-progress`. During 600 ms JS and layout tasks,
requested movement reached scanout in 2.7 ms and 3.8 ms respectively, before the
workload ended. These are guest input-to-scanout timestamps, not screenshot
cadence. `test_compositor_progress.py` rejects eventual/slow publication,
wrong geometry and incomplete traces. Failed runs and command transcripts are
retained in `artifacts/engine-contexts/` and the corresponding remote run dirs.

Reproduce using `run_x86.py --stages launcher,geometry,output,browser,userflow,compositor-progress`
with the normal authenticated image and a fixture prepared by
`window_progress.py`. Rust scene/input regressions cover pending UI regions,
native movement without JS commands, configure-aware surface input, output-loss
releases and allocation-failure transactions. Frontend tests exercise root and
local decoration clients, shared appearance and stable editor identities.

Final ARM native shell compilation passed (`surfaces-arm09`); ARM VM behavior
was not requalified by this x86 run. Bootstrap source-policy checks passed.

### Userflow optimization qualification (2026-11-02)

The normal shell build now compiles Skia's fixed-size raster copies as compiler
intrinsics, keeps captured pixels in BGRA, copies only visible rows without a
redundant clear, and enables the engine's partitioned HTTP memory cache. Cache
replacement removes the previous matching representation (reload previously
left a stale first match). Each partition retains at most 16 MiB of body data,
128 completed entries and 64 pending entries; the cache indexes 16 partitions.
In-flight owners can outlive partition eviction. These are normal build changes,
not an optional performance mode. SDK source pins and exact build flags are
recorded in shell provenance for both architectures.

Matched x86 runs on mind, three action samples (six root-navigation samples),
using guest input-to-scanout timestamps:

| Action | Before median | After median |
| --- | ---: | ---: |
| Open another Library | 1208 ms | 554 ms |
| Open image | 1393 ms | 694 ms |
| Enter Source | 205 ms | 123 ms |
| Enter CopyTarget | 197 ms | 115 ms |
| Return to root | 83 ms | 69 ms |

Raw baseline and final data: mind's build checkout,
`target/desktop-flow/flow-opt-baseline01/` and `flow-opt-timing01/`.
The combined `flow-opt-heap01/` run also passed output reflow, context menus,
compositor progress during blocking work, and eight real-fetch cache checks.
The cache negative control `flow-opt-cache-control01/` fails when default fetch
returns stale A after reload stored B. `http_cache.prepare` creates its fixture;
`--stages http-cache` executes it through the ordinary browser and backend.
`test_http_cache.py` separately checks body/count eviction, including empty bodies.

A stress run (`flow-opt-final01/`) exposed an allocator lock stall: all 505
profile samples were in the deallocation lock's wait loop. An unmasked Vec
retirement could be preempted while holding that lock. Metadata locking now
owns its local interrupt mask and releases the lock before restoring interrupts.
`tests/heap/preemption.py` tests immediate rescheduling, nesting and unwind order;
its unmasked negative control fails. Failure capture now retains guest registers,
stack and scanout before teardown, through the session's existing QMP connection.

Reproduce on mind with an authenticated normal image and prepared fixture:

```sh
python3 -B tests/desktop-ux/run_x86.py \
  --image target/desktop-flow/image-flow-opt-heap02 \
  --fixture target/desktop-flow/fixture-cache01 \
  --output target/desktop-flow/NEW-RUN \
  --bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle \
  --stages userflow
```

The Python suite, scene/browser-services tests, allocator tests, SDK raster
bit-equivalence tests, normal x86 build and source policy checks passed. Native
ARM shell compilation passed; ARM VM timings are not qualified here. Existing
geometry/fresh-content and PNG-rotation stages also failed against unchanged
`menus08` in `flow-opt-controls01/`; they are not counted as passes. Opening the
image in userflow passes. Command transcripts and inspected image captures are
in local ignored `artifacts/engine-contexts/`; failed and ineffective experiments
remain there and in the corresponding remote run directories.

### Shared-runtime launch work (2026-11-02)

The normal engine build reuses immutable CSS syntax, then creates fresh CSSOM
objects in each document's realm. The per-thread LRU keeps at most four entries,
512 KiB of source in total and 256 KiB per entry. Small sheets and non-top-level
parser contexts use the ordinary parser. No document or GC object is cached;
relative URLs, quirks handling and namespace conversion remain per-document.

Native application surfaces now navigate an embedded HTML resource at their
real HTTPS URL. The existing document/history lifecycle builds the response
without an HTTP fetch; iframe srcdoc keeps its existing about:srcdoc semantics.
The browser and runtime host still use ordinary network navigation. Userflow
rejects an HTTP request for the app surface bootstrap and verifies one runtime,
one mount per child, and actual collection of closed child documents.

`css_syntax.prepare(source_fixture, output_fixture)` adds the CSS regression
page to an existing owned fixture. `--stages css-syntax` exercises mutation of
one CSSOM without changing its peers, relative URLs, changed source, eviction,
closed documents and standard/quirks contexts in the real engine. Fixture bytes
are checked before boot. Combine with `userflow,menus,compositor-progress,audio`
for the application and native-surface regressions; use `--cpus 1` for SMP1.

On mind/x86 KVM/SMP4, baseline `runtime-baseline02` and final combined
`app-fast-matched01`/`app-fast-matched02` give these guest input-to-scanout medians.
Baseline has three repetitions, final has six; root navigation has twice as many
samples. These use the same frontend and userflow. Directory navigation is not
improved by these changes.

| Action | Baseline | Final |
| --- | ---: | ---: |
| Open Library | 463 ms | 324 ms |
| Open image | 690 ms | 555 ms |
| Enter Source | 139 ms | 148 ms |
| Enter CopyTarget | 129 ms | 118 ms |
| Return to root | 113 ms | 119 ms |

CSS reduced the launch median to 352 ms in its candidate run. An additional
rendering-task consolidation was tried independently and in combination. It
improved image opening to 499 ms in the combined x86 runs, but ARM `app-final-arm`
failed audio-window retirement after cancellation, despite repeated GC; later
userflow and cleanup were consequently unqualified. That failure led to the
timer-retention investigation below; the failing trace and experiment patch remain.

The retained CSS/bootstrap combination passed userflow, menus, compositor
progress, audio/native ended, CSS isolation and cleanup on mind SMP4
`app-fast-full04`, mind SMP1 `app-fast-single01`, and Spark1 `app-fast-arm01`.
Normal ARM/x86 builds, the host suite, and updated harness regression tests also
passed. These results do not qualify unrelated desktop workflows.

Raw traces, failures, captures, input manifests, frozen images, experiment patch
and all samples are retained under local ignored
`artifacts/shared-runtime/optimization/`. Remote runs are in the build checkout's
`target/desktop-flow/`; `comparison.json` in the local archive includes every
candidate rather than only favorable runs. The normal build uses
`scripts/remote.sh build`; there are no runtime optimization switches.

### Rendering queue and timer retirement (2026-11-02)

The rendering update already visits every eligible document in its event loop.
Queue one loop-owned update, coalescing further pulses while it is pending.
Closing the first eligible window cannot cancel another window's update.
This does not make JavaScript execution independent within a shared runtime.

A delayed GC marking trace on ARM (`retire-stress04`) found a timer callback
retaining a closed document through an unrelated `SVGSVGBox`. The callback's
raw capture storage was conservatively scanned; tagged/scalar payload storage
could therefore act as an accidental GC edge. Timer payloads now live in a
GC cell with explicit callback, argument and script edges. The remaining closure
captures only its owner and that cell. No architecture-specific behavior or
optimization switch is introduced. Temporary parent-map tracing is archived,
not part of the normal build.

Embedded surface bootstrap also exposed a cold-start ordering race: a child
could attach before its host registered mount callbacks. Such children now stay
pending until host registration; no uncommitted host document is accessed.

`test_render_queue.py` executes the production rewrite and rejects duplicate
per-window tasks and window-owned cancellation. `test_timer_tasks.py` executes
the production GC visitor with poisoned inactive scalar storage and rejects
missing live edges. `test_runtime_mount.py` checks both host/child orderings.
The `audio-retirement` VM stage plays and closes eight successive players and
checks full waveform output, native retirement and actual child collection.
It handles cached file requests and cumulative counters of a reused worker.

Reproduce with the normal desktop harness and prepared fixture:

```sh
python3 -B tests/desktop-ux/run_x86.py \
  --image target/desktop-flow/image-mixer-x86-01 \
  --fixture target/desktop-flow/fixture-app-fast01 \
  --output target/desktop-flow/NEW-RUN \
  --bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle \
  --stages userflow,menus,compositor-progress,audio,audio-retirement,css-syntax
```

Use `--cpus 1` for x86 SMP1; ARM uses the same stages through `arm.py run`.
Raw diagnostic sources, traces, failed attempts and normal build transcripts
are in ignored `artifacts/render-retirement/`; remote VM runs remain under
`/home/crab/Projects/AluminOS-build/target/desktop-flow/` on their runners.

The SMP1 stress run `retirement-final2-smp1` also exposed excess silence after
EOF: the seventh playback retired 194400 frames with exactly 383360 nonzero
samples, exceeding the unchanged 193440-frame bound. The upstream mixer kept
returning full zero-filled buffers after its available source extent ended,
until its main thread processed the pause. The common mixer now returns only
available timestamped data and advances its source clock by that extent.
Actual silent samples and timestamp gaps remain valid output; no sample-value
heuristic is used. `test_audio_mixer.py` checks EOF, partial blocks, starvation
and recovery, silent data, timestamp gaps and overlapping tracks. The failed
SMP1 run and its waveform remain archived; the gate was not relaxed.

Final normal images `image-mixer-arm01` / `image-mixer-x86-01` passed all eight
stages above on Spark1 ARM SMP4 (`retirement-mixer-arm01`), mind x86 SMP1
(`retirement-mixer-smp1`) and SMP4 (`retirement-mixer-smp4`). Each run includes
one normal playback plus eight repeated play/close cycles: every native delta
is exactly 192000 submitted/completed frames and 383360 nonzero samples.
All closed child documents were collected. Guest userflow timing validation,
menu surfaces, compositor progress, CSS isolation and cleanup passed. Both
normal builds and the full host suite passed; the added mixer regression was
also executed on both runner architectures. `verification.json` in the ignored
archive summarizes these runs. Native image-viewer captures were inspected.

Those captures exposed a font-selection difference, investigated below.

### Shared native font selection (2026-11-02)

The historical ARM SDK had a FontPlugin fix absent from x86: passing generic
family names to Fontconfig as literal `FC_FAMILY` values instead of parsing
name-pattern syntax. On x86, `sans-serif` selected Liberation Mono even though
a direct literal query correctly selected Liberation Sans. Font resources and
fonts.conf were already identical. Normal builds now compile the same verified
FontPlugin source for both targets, using its authenticated Fontconfig compile
row; unsupported SDK revisions fail admission instead of silently diverging.

The new regression also exposed a common `system-ui` issue: the pinned parser
represents it as an unquoted identifier, so font lookup previously fell through
to a default face without matching requested weight/slope. Shared FontComputer
selection now resolves that generic identifier through normal UI font matching.
Quoted `"system-ui"` stays a named family; generic identifiers are case-insensitive.
Neither application CSS nor architecture-specific family overrides are used.

`font_selection.prepare(source_fixture, output_fixture)` prepares the owned
fixture. `--stages font-selection` checks eight generic families against explicit
Liberation faces using DOM and canvas metrics, normal/bold/italic styles, Latin
and Cyrillic, quoted-family semantics and proportional/monospaced widths. It also
waits for the actual rendered result. Run alongside
`userflow,menus,compositor-progress,audio,css-syntax` for application regressions.

The original x86 image fails this test (`font-before02`); Fontconfig-only fixes
on both architectures exposed the system-ui failure (`font-final-x86-01` and
`font-final-arm01`). All failed runs, diagnostic source, build provenance and
captures remain in ignored `artifacts/font-parity/` and the corresponding remote
`target/desktop-flow/` directories. Temporary diagnostic logging is not shipped.

Final builds `image-font-final-x86` and `image-font-final-arm` passed userflow,
audio, compositor progress, menus, CSS isolation, font selection and cleanup on
mind/Spark1 SMP4 (`font-final-x86-02`, `font-final-arm02`). The font-selection
stage and cleanup also passed x86 SMP1 (`font-final-smp1`). Input-freezing tests
passed for both target databases; harness stage-asset, userflow and x86 tests
passed. The generated FontPlugin and FontComputer sources have identical hashes
across targets (`font-provenance.json` in the archive). Native captures of the
font panel and image viewer were inspected; the offline pixel comparison is retained
with both SMP4 captures. Results are recorded in `verification.json`.
