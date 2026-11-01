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

### Coherent frame publication and heap ownership

Frame transactions and per-heap allocator ownership are implemented. Independent
compositor execution and native management of retained decorations remain unfinished.
The ordinary-browser `window-progress` case remains failing: 600 ms JS/layout
work prevents peer callbacks and frames (mind `browser-progress-red01`).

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
