# Goal 3 acceptance status

Stage 1 implementation and guest checks pass; scoped independent review completed.
Stage 2 remains open. Stage 3 now has the matched-protocol 200-event table in
[RESULTS.md](../input-latency/RESULTS.md), with explicit endpoint and viewport
limitations. This is not whole-Goal-3 acceptance.

## Current requirement audit

| Requirement | Evidence and present limit |
|---|---|
| Display trait, ramfb and virtio-gpu implementations | Browser State holds `Box<dyn Display>`; shared conformance runs against both implementations. `backing-compact-green.log` has 16 GPU tests including shared conformance. |
| Desktop panels on GPU, ramfb regression | ARM and x86 panel captures/pixel checks under `evidence/{arm,x86}-{gpu,ramfb}`; native ramfb input regression under `evidence/input-irq-ramfb`. |
| Original browser Image pages, damage-only transfer/flush | Retained original-image mapper and driver model checks; `latency-native4-span` has 610 direct publications with zero composition/copy bytes and damage rectangles. Extent translation keeps original pages and per-fragment DMA checks. |
| No composition when browser covers output | Demonstrated for the tested opaque browser path. User explicitly excludes IME from Goal 3 (scope clarification after final-source verification); existing preedit fallback is preserved and is not an acceptance blocker. |
| Chrome in the same resource; ADR0097 exclusion | Chrome generation/stride tests and retained-reader rejection tests; fenced flush/detach precedes release. Scoped independent safety review found no new blocking defect; see the review record. |
| Google interaction | Desktop’s working sing-box outbound installed on all three Sparks with root-only backups, preserving host DNS/routing/TUN settings. Google HTTPS returns 200 on all three; Guest home, submitted search results and wheel scrolling with images were inspected; [evidence and input-fidelity limits](GOOGLE-SWITCH.md). |
| 200 textarea keys and 200 wheels, native and Linux4 | Independent host-clock replay passes for every recorded full run. RESULTS.md retains all revisions, raw evidence paths, viewport differences and endpoint limits. Two full final-source runs have identical manifests matching the local implementation. |
| Guest receipt, paint and flush-issued stamps | Mandatory logger; latest full run records 613/614/1847 stamps and 400 unambiguous measured phase sequences. No host/guest timestamp subtraction. |
| I12 input-latency comparison | Both final-source runs are retained. Wheel p50 is 13.024 and 14.316 ms; the latter exceeds the Linux baseline. I12 parity remains unproven. |
| SPEC and ownership ADR | `drivers/virtio/SPEC.md`, proposed ADR0121 and ADR0122 exist. GOAL.md §6 requires independent review before ADR acceptance. Authorized scoped review completed; padded-layout conformance finding fixed and package tests pass. See [review record](../../audits/2026-10-30-goal3-independent-review.md) for limits; no full milestone certification. |

This is a requirement audit, not an independent architecture audit. It does not
mark missing evidence as passed. The entries below are chronological and may
describe earlier states superseded by this table and RESULTS.md.

Implemented prerequisite: the shared virtio SplitQueue can publish a readable
request chained to a writable response. It retains both buffers until a valid
head completion, bounds used length by response capacity, rejects tail
completions and quarantines failed publication. Existing single-buffer consumers
retain their original behavior. No unsafe budget increase.

Verification runner: spark-3, nightly-2026-10-26, four Cargo jobs, isolated
`/home/crab/Projects/AluminOS-goal3` driver test workspace. New request-chain tests
first failed with the missing submit_request method. Full virtio suite then
passed. See queue-tests.log for the latest complete test run.

Implemented GPU control foundation: modern PCI GPU profile, both queue setup,
generation-stable scanout count, fenced GET_DISPLAY_INFO, bounded polling and
sticky failure with retained owners. The five GPU tests cover correct discovery,
monotonic fence IDs, malformed/short/unfenced/wrong-fence responses, timeouts,
partial allocation, failed doorbells and configuration rejection. All 41 virtio
tests pass on spark-3; `gpu-tests.log` is the current result. `gpu-red.log`
records the initial missing-driver failure. `drivers/virtio/SPEC.md` maps the
implemented protocol to virtio 1.2 and explicitly lists remaining commands.
Architecture source policy and diff whitespace checks pass. No guest GPU run yet.

Implemented resource core: original-Image mapper contract with typed DMA entries,
create/attach, validated damage transfer and flush, scanout selection and fenced
retirement. Model tests verify original allocation identity, SurfacePool reader
exclusion until retirement, exact partial-transfer offset/rectangle, no partial
publication for invalid damage, and retained leases after every resource-command
failure. All 45 virtio tests pass; `resources-tests.log` is current. The initial
failure is retained in `resources-red.log`. These are model tests, not guest
zero-copy evidence. One production unsafe trait and two simulator unsafe sites
are documented in proposed ADR0121; independent safety review remains pending.

Native Image-page mapping is now implemented through the authentic Host mapping
owner and DMA domain. It retains the original Image, resolves only Normal RW
backing, emits page-bounded DMA entries including partial edge pages, and uses
the same domain checks as owned DMA buffers. The 17 table tests pass, including
the new translation bounds/permissions test (`mapping-tests.log`). ARM and x86
native input-profile compile checks are recorded in `native-arm-check.log` and
`native-x86-check.log`; this profile compiles the new mapper but does not run it.
A pre-existing x86 unsupported-reservation error conversion was corrected to
allow the x86 check. No guest GPU run or independent safety review yet.

Common Display integration is implemented. Ramfb's architecture adapters use
one driver-level damaged Image copier; GPU RetainedDisplay keeps its host
resource and releases guest backing only after fenced flush/detach, so subsequent
Images transfer only damage. Per-presentation copied-byte reports and a cumulative
display copy counter are available. Shared host conformance checks both formats,
exact output, unchanged pixels, invalid damage, reader release and copy reports
against both driver implementations. The current suite has 55 passing tests
(8 display, 47 virtio), recorded in `display-tests.log`. This is model evidence;
no guest scanout or end-to-end raster copy claim follows from it.

Stage 1 guest verification (2026-10-30):

- ARM/KVM GPU: `evidence/arm-gpu/result.txt`, rendered `display.png` and checked
  QMP `display.ppm`; original run retained on spark-3 under
  `/home/crab/Projects/AluminOS-goal3-native/target/xtask/logs/run-1793313138627586050-1711819`.
- ARM/KVM ramfb regression: `evidence/arm-ramfb/`, run
  `run-1793313177171213688-1719618` under that same runner root.
- x86/TCG GPU: `evidence/x86-gpu/`, run
  `/home/crab/Projects/AluminOS-goal3-x86.BZHEik/target/xtask/logs/run-1793313215634952605-388658` on spark-2.
- x86/TCG framebuffer regression: `evidence/x86-ramfb/`, run
  `run-1793313284321333365-402350` under that same spark-2 root.

All four captures are byte-identical at 1024×768. The ARM GPU PNG was visually
inspected. Each run passed actual QMP pixel checks and clean host-QMP-quit
classification, plus post-switch memory/ACPI verification. Artifact hashes,
commands, source manifests and serial/QMP logs are retained locally; large
pinned QEMU/firmware binaries remain in the runner evidence directories.

The first ARM GPU attempt correctly failed for missing firmware framebuffer;
its serial/result are retained under `evidence/arm-gpu-no-framebuffer`. The
pinned firmware's GPU GOP is PixelBltOnly. GPU boot now requires no Limine linear
framebuffer and creates output after authenticated native admission. Ramfb boot
retains its original framebuffer validation. Firmware Commands.c source is
retained in the external archive as `reference/firmware-gpu-commands.c.txt` (see [artifact locations](ARTIFACTS.md)); its ExitBootServices callback resets
device status, and native handoff independently requires initial status zero.
A distinct GPU launch contract/token authorizes this premise, never an input or
network token. Host launch tests reject GPU devices under the ramfb contract.

Host launch verification: `launch-tests.log` (4 passed); `launch-regression.log`
(39 library + 14 launch + 8 network passed; 3 pre-existing ignored tests).
Architecture source checks pass. Independent safety/design review is pending.

Next work:

1. Select the GPU output for the browser and present SurfacePool Images directly,
   bypass fullscreen composition, and paint chrome only under exclusive write
   admission. Track scene damage and all raster-to-scanout copies.
2. Run Google interaction and collect actual zero-copy surface evidence.
3. Implement host-clock QMP/flush correlation, guest stamps, and native/Linux4
   textarea/wheel trials (200 each), raw samples and latency table.
4. Complete independent review and the full acceptance audit before accepting
   ADR0121 or marking Goal 3 complete.

Damage compositor increment:
- Added bounded `CpuRenderer::render_damage` for existing RGBA output frames.
  Moved-panel presentation now recomposites only its old/new bounding rectangle.
- Scene tests on spark-3: 18 passed, one pre-existing benchmark ignored. New
  tests first failed for missing API, then verified full-render equivalence,
  translucent overlapping damage, preservation outside damage and in padding,
  and rejection of BGRA destinations before writes.
- ARM GPU and ramfb guest cases passed again with damage composition; captures
  in `evidence/arm-gpu-damage` and `evidence/arm-ramfb-damage` are pixel-identical
  to each other and the earlier full-composition capture. GPU capture inspected.
- This is not browser zero-copy evidence: browser output/ownership conversion,
  BGRA chrome, producer damage publication and latency measurements remain open.

Chrome composition increment:
- Damage rendering now preserves RGBA or BGRA destination byte order. Added
  `composite_damage` for source-over into the existing exclusive allocation.
  Damage union is partitioned into disjoint bands so overlapping translucent
  chrome is painted exactly once, without pixel scratch storage.
- `chrome-scene-tests.log`: 19 passed, one existing benchmark ignored; validates
  original SurfacePool allocation identity, retained-reader exclusion, BGRA
  output, both chrome image formats, clipping and unchanged pixels/padding.
- `chrome-gpu-tests.log`: 12 passed, including a shared browser/chrome resource
  model test: original pages, fenced detach before write, damage transfer,
  expected host pixels and zero reported driver-copy bytes. This remains model
  evidence, not the outstanding native Google zero-copy acceptance run.
- Integration finding: the frozen browser currently receives only a window-body
  surface (960x668) while output is 1024x768. Its native surface ABI honors the
  returned stride; the paint callback currently discards its damage rectangle.
  The composition root still needs output-sized backing with a body view,
  chrome/cursor restoration policy and authoritative damage detection/publication.

Browser display integration increment:
- Browser State now owns `Box<dyn Display>`; every browser presentation goes
  through it. Composition root supplies GPU or HostDisplay. HostDisplay borrows
  the existing framebuffer mapping under the same Host/table admission, and
  supports both borrowed frames and retained Image/damage calls.
- `browser-gpu` / `test-browser-gpu` adds an explicit network+GPU launch contract
  and keeps the unchanged Google browser profile. Host test rejects other
  display contracts, duplicate GPU/ramfb devices and changed transport options.
- ARM browser build and real GPU boot succeed with unchanged accepted bundle
  `osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c`.
  `evidence/browser-gpu-first` retains the screenshot, serial and QMP transcript.
  Chrome and the genuine Ladybird error page are visible on virtio-gpu.
- Google acceptance is NOT passed: guest DNS timed out; host getent returned no
  address and a bounded resolvectl query also timed out. Harness correctly
  reports the navigation/interaction as unverified. No DNS configuration changed.
- This transitional browser path still composites into its owned output Frame
  and uses Display::present, which deliberately counts the GPU staging copy.
  Original browser SurfacePool output-sized layout, direct image presentation
  and damage publication remain required; this is not zero-copy evidence.
- Default ARM freezer encountered a pre-existing runtime-v1.h provenance mismatch.
  Runs use the previously accepted explicit candidate above, without weakening
  its pin checks or rebuilding any archive. Missing font resources were synced
  to the remote workspace before the successful browser build.

Framebuffer browser follow-up:
- The 512MiB `browser` case with the accepted large candidate stopped progressing
  in constructors, before browser presentation; retained under
  `evidence/browser-ramfb-small`. This is a failed regression attempt, not a pass.
- The matching 8GiB `browser-google` profile boots and renders the real browser
  chrome/error page through HostDisplay; retained and inspected in
  `evidence/browser-ramfb-large`. External Google DNS still times out. Physical
  QMP pointer/typing events were acknowledged, but the attempted fixture URL
  did not focus the native URL editor and did not navigate. Neither run proves
  successful Google or fixture interaction. Existing panel/conformance gates
  remain green; full browser interaction acceptance is outstanding.

Output-backed body layout increment:
- Immutable Image regions retain the original allocation/stride and exclude
  whole-surface writers. Tests cover clipped/nested views, invalid extents,
  correct raster interpretation and refusal to thaw a partial view.
- Native registry can create output-sized backing and issue a checked body
  pointer/stride, returning a cropped Image to the scene or the full Image to
  future scanout. Browser creation now uses this when its body fits the output.
- Existing snapshot retirement now copies visible rows; the cropped-content
  regression proves its displayed result and releases the old output allocation.
- `region-tests.log`: 7 surface + 2 existing content + 12 GPU tests passed;
  `region-desktop-tests.log`: all 3 content tests including new region retirement.
- Actual ARM GPU run with the accepted unchanged browser candidate and
  ALUMINOS_PAGE_LOAD=1 successfully loads the local blank HTTPS page. Physical
  Ctrl+L, typed URL and Enter navigate to https://aluminos.test/browser, whose
  real fixture form is visible in the inspected screenshot. Native logs confirm
  output=1024x768 body=32,68 960x668 stride=4096 and successful native paints.
  Evidence: `evidence/browser-output-layout`. Google diagnostic classifier still
  correctly calls the run unverified; this is layout/raster/fixture evidence,
  not Google acceptance or input-latency measurement.
- Scanout still receives the composed output Frame in this increment. Next:
  exclusive chrome publication and direct complete Image presentation, exact
  damage comparison, and a cursor/overlay policy that does not destroy retained
  browser pixels. No zero-copy native claim yet.

Direct retained presentation increment:
- Browser State now paints outside-body chrome under SurfacePool writer admission
  and presents the complete original Image. It retains the prior Image for exact
  visible-byte damage comparison (32x32 tiles, horizontal runs; no pixel copies).
- A driver-independent maximized `browser-scanout` profile supplies a 1024x732
  browser body below 36 pixels of chrome. `browser-gpu` uses that profile with
  GPU transport. Existing windowed profiles are preserved.
- `direct-tests.log`: 9 display + 7 surface + 3 content + 12 GPU tests passed;
  `direct-desktop-tests.log`: 4 content tests, including chrome equivalence and
  unchanged browser-body pixels. `direct-launch-tests.log`: 5 launch tests passed.
- Real GPU evidence in `evidence/browser-direct`: physical Ctrl+L navigation to
  the host HTTPS fixture, Tab focus and abc typing, visually inspected. Across
  46 direct presents the sampled display-copy-counter delta is zero. Dirty
  rectangle counts include 1,2,5,10, including repeated caret repaints. The
  screenshot shows abc in the textarea and the fixture's DOM editing response.
- Initial transparent blank surface uses fallback. Software cursor/preedit
  overlap also still falls back. Hardware cursor/overlay handling remains open;
  no claim is made that all fullscreen interactions bypass composition yet.
- This is native zero-copy evidence for fixture keyboard/caret frames, not the
  requested Google interaction gate or 200-event host-clock latency comparison.

Framebuffer retained-path check:
- `evidence/browser-direct-ramfb` uses the same maximized surface policy and
  unchanged browser candidate with the HostDisplay backend. Physical Ctrl+L
  navigation reached the local HTTPS fixture; inspected screenshot is correct.
- The first retained full-frame presentation reports browser-compose-bytes=0
  and actual copy-counter-delta=3145728 (1024*768*4), as expected for ramfb.
  GPU's corresponding retained path reports zero. Keyboard repaint evidence
  belongs to the GPU run above; the late keyboard-control append in this ramfb
  run was not acknowledged before teardown and is not counted as evidence.
- Both diagnostic runs still report Google interaction unverified, by design.
  No Google or latency acceptance is inferred from the fixture results.

Cursor and wheel increment:
- Optional Display cursor-plane capability keeps pointer motion independent of
  browser pixels. GPU uploads a retained 64x64 shape with fenced transfer/detach,
  then uses cursorq UPDATE/MOVE commands. Ramfb keeps the scene cursor.
- `cursor-tests.log`: 14 GPU tests pass, including strict control fences, cursor
  descriptor-only completion, original shape lease release, and malformed
  response quarantine. `cursor-desktop-tests.log`: 5 content tests pass.
- A physical wheel probe exposed missing EV_REL decoding. QMP acknowledged five
  wheel events but the old driver discarded them (`evidence/browser-wheel-missing`).
  Added advertised discrete wheel decoding and native seat routing through the
  unchanged browser pointer ABI. Positive native steps mean right/down; native
  policy is 40 CSS pixels per notch. High-resolution companion reports are
  ignored to prevent duplicate scrolling. Comparison must verify Linux's step
  policy before treating trials as equivalent.
- `wheel-tests.log`: 11 virtio input and 11 browser routing tests pass, including
  advertisement checks, direction, pointer hit-testing and no shell repaint.
- Real guest run `run-1793317010207372578-2425972` on spark-3 receives all five
  wheel reports and dispatches all five successfully. The inspected screenshot
  shows abc and the panel scrolled from row 0 to halfway through row 2 (200px).
  The frozen browser did not fire the fixture's DOM wheel counter. The fixture
  now stamps actual scroll events separately; that revision awaits a guest run.
- This is functional wheel verification, not host-clock latency measurement.
  Google, chrome-only direct painting, Linux4 equivalence, full latency trials
  and independent review remain pending.

Chrome-only retained publication:
- Shell redraws with unchanged eligible browser geometry now defer to a retained
  publication. All scene/display readers are released before exclusive chrome
  writes; only the rectangles outside the browser body transfer and flush.
  New browser images still use exact tile comparison. Ineligible geometry and
  body preedit retain the explicit fallback.
- `evidence/browser-chrome`: physical abc, five wheel notches, Ctrl+L, x,
  Backspace and Escape. All four chrome publications report one damage rectangle,
  zero browser composition bytes and zero copy-counter deltas. Inspected image
  shows preserved abc and the 200px scroll with scroll-events=5. The URL field
  is empty after the deliberate select-all/x/Backspace edit. No browser pixels
  were lost during chrome publication. Build and source-policy checks pass.
- The scroll-event marker is now verified. DOM wheel-event count remains zero
  on this frozen browser and is retained as a diagnostic, not acceptance proof.

Latency tracing increment (acceptance still open):
- `evidence/browser-trace` records actual host-clock QMP entry and resource-flush
  trace events from the pinned QEMU. Both use its gettimeofday/microsecond log
  backend. The native and Linux launchers now offer the same two trace events.
- `evidence/browser-stamps` has 11 physical receipt stamps, 156 paint-complete
  stamps and 351 flush-issued stamps, using the existing native boot clock.
  Flush stamps are recorded before request encoding and logged after all flush
  fences; no host/guest clock subtraction is performed.
- `tests/input-latency` contains the shared fixture contract, strict offline
  correlation and a native serialized collection controller. On-demand capture
  uses a monotonically numbered request file and records trace bounds around
  QMP screendump. Startup file races and non-string filename serialization were
  found by the first pilot and fixed; successful collection is still pending.
- `latency-parser-tests.log`: 5 tests pass, including caret exclusion, ambiguous
  flush rejection, capture races, clock regression and nearest-rank statistics.
  `latency-qmp-tests.log`: 39 xtask library tests pass (2 existing ignored).
  Neither result is a 200-event native/Linux4 latency comparison.

Verified latency pilot:
- `evidence/latency-native-pilot` contains five key and five alternating wheel
  trials, all accepted by serialized collection and independent offline replay.
  Each capture hash and marker sequence was verified. The final PNG was visually
  inspected: five a characters, five scroll events and scrollTop=40. Two explicit
  warm-up key events are unmeasured and separately recorded. The analyzer exits
  incomplete because counts are five, not 200; this is not a comparison table.
- Earlier strict pilot rejection exposed real initial-size behavior: the frozen
  browser pads backing stores by 256 pixels while resizing (1280x988 initially),
  then shrinks after its existing timer. These initial surfaces fail the current
  exact-viewport direct eligibility and use composition. The current direct
  path therefore does not yet meet the all-covered-browser invariant from the
  first page paint. Support for oversized retained backing remains required.
- Host DNS was rechecked with bounded getent/curl on spark-3; resolution still
  times out. Google interaction remains unverified, without host DNS changes.
- Added an explicit `browser-gpu-smp` ARM profile and v6 four-CPU GPU contract.
  `gpu-smp-launch-tests.log`: six launch tests pass, including rejection of
  single/four-CPU contract mismatches. Actual four-CPU guest pilot is pending.

Oversized backing correction:
- Display now accepts a larger Image and scans out the top-left output viewport.
  GPU resource dimensions preserve the original tight stride; SET_SCANOUT and
  damage use output dimensions. Ramfb honors the larger source stride. New or
  changed resource geometry requires complete visible initialization.
- `oversized-red.log` records the rejected larger Image before implementation;
  `oversized-tests.log`: all 15 GPU tests pass, including both display formats,
  original allocation identity, shared ramfb/GPU viewport pixels and exclusion
  of unused backing columns. The first guest attempt caught an extra immutable
  region reader held across chrome editing; explicit reader retirement fixed it.
- `evidence/browser-oversized`: real four-CPU guest initially allocates
  1280x1024 with browser body 1280x988 at (0,36), stride5120. The first displayed
  frame is direct with zero copy-counter delta, and subsequent transfers stay
  inside 1024x768. Initial rendered page inspected. Five key and five wheel
  trials subsequently pass. Ramfb guest regression for this change is pending.

Native4 full-count capture (before oversized correction):
- `evidence/latency-native4-200` contains 200 accepted key and 200 accepted wheel
  trials with zero rejections, hashes, all captures, raw traces and offline replay.
  Four vCPUs are pinned to host5,6,7,8 and emulator9 with 8GiB RAM. Final image
  inspected: 200 measured a insertions, 200 scroll events and scrollTop=0.
- This is the marker-defined host flush endpoint: the DOM input response can
  follow the first visible character paint, so it must not be described as the
  earliest changed character pixel. Linux4 matching collection and the final
  comparison are still missing. Later relevant code changes require a fresh
  acceptance run; this capture remains reproducible intermediate evidence.

Oversized ramfb regression completed:
- `evidence/browser-oversized-ramfb`: the initial larger-stride retained
  presentation succeeds; physical abc and five wheel notches render correctly.
  Inspected screenshot shows abc, scroll-events=5 and scrollTop=200. Ramfb's
  software pointer remains visible. This is functional regression, not a zero
  CPU-copy claim for the framebuffer backend.

Chrome-generation and final measurement update (2026-10-30):

- Ten display tests pass, including vertical merging of adjacent dirty tile runs.
- Registry chrome-cache test passes: retained readers reject writes; full-width
  foreign writers preserve the stamp, partial-stride writers invalidate it, and
  replacement allocations start unpainted. Eleven browser input tests pass with
  the 120 CSS-pixel wheel policy matching stock Linux.
- Both final 200-key/200-scroll runs have zero rejected samples; independent
  replay and rendered final captures were checked. See the linked results table.
- The latest native run uses oversized backing support and cached chrome from
  its first frame: 609 direct publications, all compose/copy deltas zero.
- Remaining: Google interaction (external DNS unavailable), body preedit policy,
  independent architecture/safety review, and I12 scroll-latency parity.

Fallback damage verification (2026-10-30):

- Desktop records clipped old/new extents for moves, removals, cursor and title
  changes. Replaced browser images use shared exact tile comparison; unchanged
  images produce no damage. The browser composition output is frozen and
  reclaimed across completed presentation without a second guest scanout copy.
- `fallback-red.log` records missing-method failure; `fallback-tests.log` has
  19 desktop tests and 10 display tests passing. Latest shared GPU/ramfb
  conformance has all 15 GPU tests passing (`final-display-conformance.log`).
- GPU direct-path 5+5 regression: remote run
  `run-1793321197354637528-3198213`, collector accepted all ten events.
- Ramfb software-cursor fallback: `evidence/browser-damage-tiles-ramfb/`.
  Actual QMP typing produces abc; five 120-pixel wheel notches reach scroll=600.
  Final pixels are byte-identical to the inspected pre-tile-comparison capture
  in `browser-damage-ramfb/display.png`. Repeated caret updates now copy 8192
  bytes to ramfb rather than the entire 2998272-byte browser body. The first
  output and resource/geometry transitions still initialize their full extent.
- Body preedit continues to require composition; no universal zero-copy claim
  is made while the requested policy choice remains unanswered.

Backing-command compaction experiment (2026-10-30):

- The mapper still authenticates every original page fragment. GPU command
  encoding merges only adjacent certified bus ranges whose combined length fits
  u32. No change to backing lifetime, damage, flush fences or quarantine.
- `backing-compact-red.log` proves the new partial-edge-page test failed before
  implementation. `backing-compact-green.log`: all 16 GPU tests pass, including
  shared conformance, gaps, reverse range order and retained-reader exclusion.
- `evidence/latency-native4-compact/` has a fresh 200+200 run and independent
  replay: key 116.430/127.179 ms, wheel 20.181/32.728 ms (p50/p99), zero rejected
  samples. All 609 direct publications report zero composition/copy bytes.
- This is not an end-to-end performance win. The current comparison table uses
  this newer run and preserves the previous evidence. I12 remains open.

Input-wakeup prerequisites and fresh-delivery measurement (2026-10-30):

- Input driver MSI-X setup now reuses guarded PCI assignment/readback. Failure
  retains queues and resynchronizes input. Arm/recheck consumes no events;
  backpressure suppresses notifications. Native hardware routing is not wired.
- Red/green logs: `input-msix-red.log`, `input-msix-device-tests.log` (14 passed),
  `input-msix-network-tests.log` (13 network tests passed). No new unsafe sites.
- Fresh input enters the ordinary ready queue; only BUSY retries wait 1 ms.
  One-outstanding-delivery exclusion remains. `input-delivery-red.log` and
  `input-delivery-green.log` retain the failing baseline and 12 passing tests.
- `evidence/latency-native4-ready/`: 200 key + 200 wheel events, zero rejected,
  independently replayed. Key 115.757/126.335 ms; wheel 14.245/22.690 ms (p50/p99).
  609 direct publications have zero composition/copy bytes. Final pixels match
  the earlier inspected native capture exactly. See RESULTS.md for all runs.
- I12 remains unproven: current wheel p50 is slightly above the recorded Linux
  result. Additional authenticated input routes and epoch/wait integration are
  still required for event-driven input wakeup; no polling constant was changed.

Native input interrupt integration (2026-10-30):

- The retained ITS now accepts separately authenticated input requesters with
  disjoint ITTs/events/LPIs. AP IRQ entry admits eight independent bindings.
  Existing network ownership and IRQ counting remain intact. ADR 0122 is proposed.
- Dispatcher idle rechecks a bounded set of independent IRQ observations. The
  input notifier uses the existing owner epoch/WaitDomain; queue arm/recheck
  closes completion races. Shutdown/terminal publication detach the notifier.
- `evidence/input-irq-pilot/`: five keys + five wheel events, all accepted;
  network 8192, keyboard 8194 and pointer 8196 independently delivered on CPU 2.
  Final frame inspected. This profile has no periodic input sleep cap.
- Platform observation tests and five controller/accounting tests pass. The
  pilot's offline replay correctly reports incomplete sample count (five/type),
  not a completed 200-event comparison. Full remeasurement is separate.

- `evidence/latency-native4-irq/`: pinned 200 key + 200 wheel samples, zero
  rejected; independent replay matches key 113.524/121.980 ms and wheel
  14.681/22.505 ms p50/p99. All 610 direct publications have zero composition
  and copy bytes. Final image inspected and pixel-identical to the prior run.
  Receipt/paint/flush stamps: 611/614/1847. I12 remains open: wheel p50 exceeds
  the recorded Linux4 13.888 ms. No general speedup claim follows from this run.
- `evidence/input-irq-ramfb/`: non-SMP polling fallback builds/boots and responds
  to real abc input plus five 120 px wheel notches. Captured frame inspected.
  Diagnostic launcher exit 1 is the unexercised separate Google gate, not a
  claim of full browser acceptance. The host Google DNS check still times out.

Fixed repeatability check (2026-10-30):

- Two predeclared added runs per system completed 200 keys and 200 wheel events
  each, all accepted and independently replayed. Evidence:
  `evidence/repeatability-irq/`; full per-run table in RESULTS.md.
- Native wheel p50 is higher in all three pairs (5.7%, 9.5%, 10.2%); I12 remains
  open. Native key p50 and both p99 values are lower in every pair. No population
  equivalence claim is made. Final captures match inspected prior images.
- Found a measurement defect: auxiliary guest timestamps used the try-only
  emergency logger. Receipt, paint and flush records now use the existing
  mandatory foreground console path, capturing time before acquisition and
  failing acceptance if writing fails. Repeat runs preserve the earlier source;
  the corrected build has a separate verification pilot.
- Corrected timestamp logger pilot: `evidence/latency-record-pilot/` accepts all
  five keys and five wheel trials; final pixels match the inspected input pilot.
  It records 28 receipt batches (including all six a presses with warm-up), 29
  paints and 72 flush stamps. All 72 resource/rectangle pairs match the complete
  final suffix of the host flush trace. Firmware reuses resource IDs, so numeric
  resource filtering alone is not a valid boundary. No panic/owner failure.
  This is a functional pilot, not replacement 200-event performance evidence.

Corrected full guest-stamp collection (2026-10-30):

- `evidence/latency-native4-stamps/` has 200 keys + 200 wheels, all accepted,
  independently replayed; host key p50/p99 113.650/121.902 ms and wheel
  14.647/23.385 ms. Current RESULTS.md table uses this measured revision.
- All 608 direct publications have zero composition/copy bytes. Final pixels
  match the previously inspected native frame. Counts: 613 receipt batches,
  613 paint stamps, 1844 flush stamps; complete guest flush signatures match
  the final host-trace suffix. All 400 measured phase intervals are unambiguous.
- Guest-only wheel receipt→paint p50 is 10.984 ms, paint→flush-issued 3.470 ms.
  These distributions narrow profiling, not prove a specific operation is slow;
  no host/guest timestamp subtraction or percentile addition is performed.
- New phase-attribution tests first failed for the absent analyzer, then all
  ten harness tests passed, including missing records and ambiguous paint.
  I12, Google, IME policy and independent review remain open.

Contiguous-span DMA admission (2026-10-30):

- Diagnostic mapping records are deferred until flush fences finish. The
  pre-change pilot (`evidence/map-profile-before/`) measured a 2.302 ms median
  for 769-entry image mapping. The span-proof pilot (`map-profile-after/`)
  measured 0.020 ms; final images match and all ten input trials are accepted.
- A retained healthy Normal/RW intention must cover the entire nonempty image
  before a single translation can derive its page-fragment addresses. Fragmented
  images keep the original endpoint checks. Every fragment retains DMA aperture,
  mask/window validation and the original Image lifetime. No address cache or
  additional unsafe site. Mapping-admission errors propagate; only absence of
  one containing intention permits fallback. ADR0121 and SPEC.md describe this.
- Red test log and 19 passing table tests are retained with the pilot. Tests
  cover complete/interior spans, overflow, empty ranges, permissions, fragmented
  physical mappings and Device memory. An initial BootFramebuffer test was
  corrected because the synthetic encoder supports only Normal and Device;
  its descriptor mismatch was not a production translator defect.
- `evidence/latency-native4-span/`: 200 keys + 200 wheels, zero rejected and
  independent replay. Key p50/p99 111.255/122.247 ms; wheel 13.628/21.439 ms.
  All 610 direct publications report zero composition/copy bytes. Final pixels
  match the inspected prior image. Guest counts: 613 receipts, 614 paints,
  1847 flushes; all measured guest phase intervals correlate unambiguously.
- This run is below the original Linux4 baseline in all four values, but wheel
  p50 is nearly equal to the fastest Linux repeat (13.619 ms). It is evidence
  of improved mapping and a narrower latency gap, not stable I12 acceptance.
- x86 input-profile compile check passes after forwarding the extent API
  through each architecture's existing mapping ownership layers. The full run
  precedes the final error-propagation tightening; a separate final-source
  native pilot verifies that change without replacing the full-run evidence.
- Final admission-error propagation pilot: `evidence/span-admission-pilot/`, all
  five keys and five wheels accepted, final pixels match the inspected pilot.
  This unpinned functional pilot is not used as a comparative latency result.

Final-source pair (2026-10-30):

- `evidence/final-source-pair/`: two predeclared runs, each with 200 keys and
  200 wheels, zero rejected and successful independent replay. Identical source
  manifests match local kernel/architecture/driver/UI Rust sources.
- Key p50/p99: 112.796/121.015 ms and 111.974/119.885 ms. Wheel:
  13.024/20.993 ms and 14.316/21.488 ms. Both results retained; I12 remains
  unproven because the second wheel p50 exceeds recorded Linux values.
- Final frames match the inspected native result. All 610/609 direct publications
  have zero composition/copy bytes. All 400 guest phase sequences per run are
  usable; receipt/paint/flush counts 613/614/1847 and 613/613/1846.
- The final-source evidence gap is closed. Remaining acceptance is blocked by
  Google connectivity, the unresolved body-preedit policy, and authorization
  for the required independent review. Performance parity remains unproven;
  further repeated runs alone would not fix it or satisfy the other gates.

User scope clarification: IME is not needed for Goal 3. Existing IME behavior is
preserved; no preedit relocation is authorized or required. Independent read-only
review of the implemented diff and ADR0121/0122 is now explicitly authorized.
