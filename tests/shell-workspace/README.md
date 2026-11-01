# Native workspace UI gate

The shell maximizes/restores and tiles/restores actual native windows through
its existing geometry bridge. Theme controls apply the six reference palettes
to live shell surfaces while retaining browser content. This is a layout mode,
not virtual-desktop hiding, and does not introduce a second window registry.

Remote source/output tree:
`spark-2:/home/crab/Projects/AluminOS-workspace-20261031-688be682`.
All builds, executable controls and guests run there; no local tests or VM.
Raw output stays under ignored `artifacts/workspace/` and `target/`.

Reproduction uses pinned nightly2026-10-26, explicit8GiB one-CPU ARM/KVM
BrowserGpu with shell and finite shell-input fixture, authenticated compile
commands, original SDK and explicitly selected candidate. Built assets are from
`python3 ui/shell-web/build.py`. The retained `artifacts/workspace/build-arm.sh`
contains exact paths; the kernel source manifest, frozen inputs/FAT, QEMU,
firmware, physical QMP transcript, serial and captures remain with each invocation.
The generic Google classifier stays unverified for this finite fixture and is
not the workspace verdict.

```sh
python3 -B -m unittest discover -s tests/shell-workspace -v
python3 -B scripts/test-shell-workspace.py FROZEN_BOOT artifacts/workspace/guest-new
# Independent appearance gate:
python3 -B scripts/test-shell-workspace.py FROZEN_BOOT \
  artifacts/workspace/appearance-new --appearance-only
```

The guest gate copies the actual primary URL through the native clipboard,
launches a second view, edits it, moves/resizes/maximizes/restores it, tiles both
views and verifies independently responsive right/bottom markers and both
retained-body hashes against scanout. It physically edits both tiles, restores
floating bounds, edits both views, applies all six palettes with readable input
ink, dismisses the launcher with Escape, retires the secondary and reopens a new
view identity. Each viewport completion is anchored to the current layout action.
Palette checks require fresh native overlay proofs. Captures are at least1s
apart during waits; they make no timing or Linux-relative performance claim.

Five executable oracle controls pin the fixed-coordinate fixture to1024x768
without overwriting a conflicting custom preference, and reject wrong or historical resize completion,
Busy/wrong-window replies, missing viewport/geometry, missing responsive markers,
and blank or old light input glyphs on the light palette. The TypeScript suite
also tests rejected/partial native admission and restore-history ownership.

Retained findings before the combined native candidate:

- `guest01` visibly tiles two real populated views but the old oracle incorrectly
  requires a nonexistent primary `Shell viewport` marker. Its replacement uses
  the current native `ViewResize` completion and responsive rendered edges.
- `guest02` passes tiling/input but its restore oracle assumes an occluded window
  is on top. The corrected sequence explicitly focuses the window before its
  content proof.
- `guest03` passes independent physical input in both tiles, then reveals an
  actual retained-reader fatal during restore. The parent traced a renderer
  command enqueued during ACK wait being skipped before the next raster.
- `appearance01/02` pass palette background changes and Escape, but visual review
  finds unreadable URL ink. The strengthened `appearance03` gate fails it.
  CSS text-fill and inline-color attempts were ineffective and removed. The
  production Document traversal misses inherited shadow updates; its separate
  original/guard-only/fixed executable controls and authenticated ARM object are
  in [the source recipe](../../toolchains/cxx/shadow-invalidation/README.md).
- `build-arm01` rejects missing pinned firmware before guest launch. The corrected
  explicit copy and later builds preserve the original failure. Initial helper
  and fixture compile failures remain in their numbered logs.

`guest08` passes all30 feature stages with explicit `query-kvm` enabled/present
and QEMU exit0. The image is frozen in
`target/xtask/logs/run-1793478824192937477-2266087/`, built from main22b1c1ed
plus the UI changes, using the explicit
`presentationhandoff01@55c3eb4425b5b7a98f0ef921a54b381af95e6fe924480dbffdd8bab1346ea0e4`
candidate. Both rendered views, the restored `b`/`Source: b` content and default
light input were visually inspected. The default neutral tokens use the exact
standard sRGB fallbacks emitted by pinned Lightning CSS; the source regression
converts original reference OKLCH fixtures and checks every neutral token.
`guest06` preserves the earlier Lab low-lightness mismatch.

`guest07` is an unresolved intermittent runtime stall after both native restore
bounds were accepted: serial stops before viewport dispatch while QMP captures
continue. It has no fatal marker. A later passing feature run does not erase
that stability failure. The replay now captures current QMP status/CPU registers
and host vCPU process status/wchan/stack on timeout before teardown. No WFI or
new idle policy is selected. Parent owns renderer diagnosis; stability acceptance
remains open until that stall is understood. `guest04/05` also retain earlier
sticky-fixture/marker-edge oracle failures, rather than rewritten passes.

Local-source TypeScript check,13 model/theme/layout tests, production DOM routing
and4 Python oracle controls pass remotely. Original production bundle fails the
new theme assertion. Source policy passes. No x86, media, virtual desktop,
minimize, sticky-maximize after display expansion, or Linux-relative performance
acceptance follows from this bounded feature gate.

Current-source `guest09` diagnoses a separate fixture mismatch after the platform
began honoring the initial GPU preference: QEMU advertised1280x800 while the old
workspace tablet math assumed1024x768. Serial/device observations kept progressing;
QMP reports running and the captured PC resolves to native `Host::now_ns`, not a
stalled restore. The fixed-coordinate helper now pins and records its initial
preference, and rejects conflicting explicit modes instead of overwriting them.
New xtask GPU diagnostics also request the matching1024x768 preference. This does
not explain the earlier `guest07` serial stall. Both runs and timeout CPU/proc
observations remain archived.

Additional physical cycles use `--cycles 5` (bounded to20), requiring actual
changed `#values` content below each editor after input in both tiles and both
restored windows. Caret changes alone fail the executable control. Native server
controls have independent `--server-controls`, `--server-inspect` and
`--server-unavailable` gates; they do not claim feed-backed Connected.

`stability-cycles01` reached an actual fatal-vector PC during the second extra
cycle. The exact frozen build13 ELF/disassembly and CPU/proc/serial observations
remain retained; parent owns cause/fix. Visitor `this` in X19 is a stack object,
not evidence of an invalid Cell root. `--fatal-build13-gdb` is restricted to that
kernel manifest and adds an18s bounded GDB read-only snapshot on timeout through
the existing QMP peer: all registers/XML description, hardware exception regs,
captured X19/FP memory, and exact-ELF vtable/canary addresses. It preserves missing
register/errors, stdout/stderr/argv/exit status and closes the owned debugger
server after detach. Three transport controls cover partial timeout, errors,
cleanup and read-only command construction. No steps/writes/inferior calls.

The single authorized same-image replay `stability-gdb02` passed all five extra
cycles and the theme/retire/reopen sequence with QEMU exit0. Since it did not
timeout, no actual GDB snapshot was generated and that transport remains
guest-unexercised. `build13-clock03/boot` validates all original FAT hashes and
changes only the copied boot-time scalar after certificate/root checks; its
executed preparation and before/after provenance remain alongside the run.
`stability-gdb01` stopped before VM launch because its first copied descriptor
lacked the source-relative pristine firmware template. Both failures and the
passing replay are retained; none closes the intermittent stability issue.

Use `--fatal-build13-gdb --gdb-preflight --cycles 20` for the controlled live
transport check followed by bounded stress on that immutable kernel. Preflight
runs only after initial rendered readiness, retains its separate `gdb-preflight/`
raw output and requires real remote x0/PC values plus detach evidence. It then
requires guest running status and rendered physical `c` input/clear before the
workspace sequence. No performance claims apply to debugger-paused runs. The
fixture intentionally vetoes `x` on an empty editor; `stability-gdb20-01` retains
that preflight-key mistake and successful transport, without starting stress.

`stability-gdb20-02` passed actual GDB preflight and rendered physical input/clear,
then13 complete extra cycles. Cycle14 primary input completed natively and
painted a wrapped Source value, but the old30px values band missed that second
line. Serial/observation progress and nonfatal CPU PCs continued; both preflight
and timeout GDB snapshots succeeded with missing FP memory retained honestly.
This is an oracle failure, not reproduction or resolution of the earlier fatal.
The values band now includes wrapped lines while excluding editor carets and
bottom viewport markers. Retained exact-frame original/fixed replay gives
false/true in `wrapped-value-red-green01.json`; ten executable controls pass.

The authorized corrected replay `stability-gdb20-03` reproduced the actual fatal
during extra cycle2 floating-secondary focus, after successful live debugger
preflight/input. The raw GDB hardware state reports ELR inside
`GC::MarkingVisitor::visit_impl` at its `ldrb w8,[x1,#8]`; FAR equals X1+8.
Visitor and constant vtable memory match the frozen ELF. X8/X9 equal the actual
stack canary loaded immediately before that instruction, which explains those
values without a vtable-corruption claim. Full registers/XML, visitor/FP/vtable/
canary memory, exact ELF/disassembly, CPU/proc, QMP/serial and captures remain in
that run. The20-cycle stability gate failed. Parent owns the native cause/fix;
no OS rebuild, candidate promotion or source workaround is part of this helper.

External Connected gate preparation (ARM only):

```sh
python3 -B scripts/test-shell-workspace.py FROZEN_BOOT artifacts/workspace/server-positive-new \
  --server-connected --external-backend-origin http://127.0.0.1:OWNED_PORT
```

The caller owns the copied backend PID/config/state/media and records binary and
exact asset-set provenance. The default helper still removes any ambient backend
origin; only this explicit canonical loopback override reaches the TLS fixture.
The gate physically launches Library and requires its ready/module/real-file-row
pixels with retained-body proofs, this native subscriber's Start/Data feed
receipts and exactly one real SSE200, then the shell's green Connected snapshot.
Receipts alone are insufficient. The three origin/environment/feed controls pass;
the positive guest remains pending the parent's GC diagnostic candidate. This
does not prove close veto, in-OS hosting or general server-switch completion.

The parent-published `gcrootdiagnostic01@c7526e62d5e19de1920c9a044a937ad596624409afa88214089acf5bbfae4674`
probe is retained in `artifacts/workspace/gc-root-replay01/`. Its owned source
copy contains 8545 files matching build13's exact manifest (`af58910f…`), uses
the old `selector-assets01` manifest4607 and legacy idle. A build-only invocation
passed layout/source verification. The replay transplanted only that new kernel
into an authenticated old13 FAT copy and refreshed only its copied clock;
resources, limine, TLS nonce/root/fixture and QEMU/firmware/runtime hashes match.

That single 20-cycle diagnostic failed at cycle 14 tiling after 13 completed extra
cycles. All five invalid-root records show the same cell first at stage 1
(embedder), kind 8 (`HeapRoot::Type::VM`), location 0; later stages retain it.
HMP reports the fatal vector, with X1 equal to the logged invalid cell. The new
ELF (`a1b75968…`) resolves LR to the MarkingVisitor constructor. No old build13
GDB addresses or hardware exception-register claim are used for this new image.
`analysis01/` retains all root lines, the exact enum header/hash, symbolizer
arguments/results and evidence hashes; `boot/transplant-provenance.json` records
every preserved/changed image hash. This identifies a VM root-gathering origin,
not a fix or stability pass. Parent owns further native diagnosis; no positive
backend guest preceded this report.

The first authorized external gate (`external-backend-session01/` and
`gc-root-replay01/backend-guest01/`) reached a real populated Library view and
native feed Data delivery, but timed out because its new evidence reader used
the copied empty `https/requests.log` instead of the owned live `fixture.log`
stdout. Serial/native work continued; there was no invalid-root record or fatal
PC in that run. The backend exited 0 and owned guest cleanup completed. It is a
host-oracle failure, not Connected acceptance: the Server popup was not reached.

The reader now uses only live fixture stdout, with a regression rejecting stale
copied-log evidence. Fourteen helper controls pass in `server-oracle04.log`.
Exact retained-frame replay (`server-proof-red-green01.json`) rejects the old
empty-log path and passes ready/real-file-row/body/overlay/feed prerequisites
with live stdout. The populated Library capture was inspected; that first gate
had not captured the Connected popup.

The separately authorized corrected gate (`external-backend-session02/` and
`gc-root-replay01/backend-guest02/`) passes all seven stages with QEMU exit 0 and
owned backend exit 0. It uses the same diagnostic ELF and old UI13 assets, with
fresh owned configuration/state/port and verified copied binary/66-file assets.
It physically launches Library, qualifies actual file rows plus native body/
overlay proofs and real feed evidence, then opens the Server popup and qualifies
the green Connected snapshot. The populated Library and Connected captures were
inspected. Escape dismisses the popup. Raw receipts and hashes are retained in
the session's `qualification.json`; the failed first gate remains unchanged.
This proves the bounded external connection interaction, not a GC stability
fix, in-OS hosting, close veto or complete server-switch lifecycle.

The external feed receipt now checks kind2 against the consumer subscription;
kind0 carries a separate producer lease. It must not accept the producer lease
as a substitute subscription. Existing URL, live-fixture, view/channel, ready,
quarantine and real SSE200 checks remain in place. Spark3
`artifacts/derp/external-feed-role-{red01,green01}.log` retains the rejected old
predicate and four passing tests. `apps/derp/tests/external_feed_replay.py` checks
14 cases against a read-only copy of the already qualified external result
`9c2ce1bac93fe12d95f7daef0f043b492061f0903e1d13d42d205563d5e294b2`,
including its hashed Library and Connected captures and typed Start3/Data2 for
subscription2. Raw replay is `artifacts/derp/external-feed-replay01.json` in the
allocated Spark3 apps tree. This starts no guest and adds no new external,
native-hosting, stability or backend-parity acceptance.

## Native Alt+Tab gate preparation (no guest yet)

The explicit `--alt-tab-controls` branch uses only physical QMP keys/pointer
reports. It requires a reviewed SHA256-pinned contract and rejects server,
backend, appearance, stress-cycle and old-address GDB options. Ordinary workspace
and x86 replay paths keep their existing behavior. New controls are discovered
by the existing workspace host-check registration:

```sh
python3 -B -m unittest discover -s tests/shell-workspace
```

Spark2 `artifacts/alt-tab/harness04.log` passes 42 controls. New negatives reject
stale/wrong native focus or editor, missing current body/overlay, leaked Tab or
Escape, modifier edges across blur, missing/duplicate presses/releases, reused
native IDs, and changed source/runtime/ELF/FAT/helper/fixture/command pins.
Native fatal detection captures existing live HMP/process diagnostics before
teardown; this gate never enables the historical GDB addresses.

The proposed one-guest sequence retains the existing two-browser layout setup,
then gates each activation on fresh completed `ViewFocus`, the actual focused
editor, and current retained-body/overlay pixels. Finite Ctrl+A/clear/c edits run
without clicking the selected editor after switching. Cases cover successive
commits, held Tab cycling, physical Shift held through Alt release, two Alt keys
with cycling after the first releases, Escape and pointer cancellation. Adopted
modifier edges must balance before blur; owned Tab/Escape must never reach a
frontend. A real close/retire/reopen then requires a fresh native window ID and
physical edits after shortcuts to both primary and reopened views. The native
Rust fixtures additionally cover three-window MRU/reverse ordering; this guest
has only two simultaneously live browsers.

Build-only output is retained at Spark2
`/home/crab/Projects/AluminOS-workspace-20261031-688be682/artifacts/alt-tab/build01/`.
Invocation `run-1793496110698587382-1251601` passed layout/source verification.
Its source is exactly reviewed `52aa8d81`: all 8672 tracked files match Git;
the only additional file is an unused standalone browser-input Cargo.lock.
Source manifest is `0ecf54de72bc26c085497bd64f7f4ddaad540fdcbb44b7a7da0aa3fe8b1eb835`;
ELF/kernel is `14388c5cc18d0a4f051ccd7416e91107ee01024ac3dd852747a7442090af30bf`.
The owned complete runtime copy is the standard-frozen
`contextinitialized-runtime01@cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411`,
with exact old selector-assets01 manifest `4607cb3d…`, fixture `80a80dc4…`,
ShellInput and legacy idle. No pending native Root installation or new app
frontend is included. The verified old13 FAT copy changes only kernel and its
owned boot clock; resources, limine, launch contract, TLS root/nonce and runtime
inputs remain identical. Preparation scripts, complete hashes and failures are
ignored artifacts. Guest launch remains held for image/helper/contract review;
this build and the host controls do not qualify Alt+Tab runtime behavior.

Frozen `build01/hostrunner01` manifest is `6aa3dfe7…`; shared helper SHA256 is
`8a462650…` and switching-module SHA256 is `dd3f4b50…`. The complete pin set is
`build01/contract01.json`, SHA256
`f9607b3bdd09fb912abe0fa822244019a9af35d0229a59b60d2e8e2386ead061`.
The real contract validator passes without starting QEMU. Exact proposed argv
is `build01/proposed-guest-command.json`; refresh only the owned paired clock
and its image manifest after review. No guest output exists yet.

The released single run (`hostrunner01/artifacts/alt-tab-guest01`) failed at
`alt-held-repeat`, return 1, after three of twelve planned activation gates.
Forward and successive-return switching passed fresh native focus/editor plus
current body/overlay admission and no-click physical clear/c edits in both
views. The primary/secondary `Source: c` captures and task focus were inspected.

The next stimulus sent Tab-down twice without Tab-up. No new focus/key/editor
completion followed. The pinned virtio driver ignores value1 for an already
held key; value2 is a distinct Repeat event. The raw evdev value was not logged,
so QMP duplicate-down acceptance proves neither an admitted Repeat nor an OS
switching defect. Guest service polls/presentation continued; HMP status was
running and the exact ELF resolved PC to `BootstrapHost::now_ns`. No native fatal
marker appeared. This is a failed stimulus gate, not full Alt+Tab acceptance.

Existing-peer diagnostics preceded teardown; no owned QEMU/fixture remained.
Shift/two-Alt/Escape/pointer/fresh-reopen and quit0 were not reached. There was no
fix or rerun. Full serial/QMP/captures and `timeout-diagnostics.json` remain in the
failed guest directory; `build01/analysis01/qualification.json` records the
partial evidence and lossless PNG-format capture provenance. The immutable
contract/image/host runner remain preserved; no broader stability claim follows.

The separately staged source correction releases an already-held Tab before
its next physical down while keeping Alt/Shift held. `alt-held-next-tab` replaces
the misleading Repeat stage name. The same correction covers Shift cycling and
post-Escape/pointer presses; the right-Alt case already released Tab between
presses. A physical edge guard rejects duplicate downs/unmatched releases, and
editing requires all shortcut keys released. Native focus/editor/current-pixel
predicates and expected adopted Alt/Shift counts are unchanged. Genuine evdev
Repeat remains unqualified by the physical guest.

The host regression executes the actual Python plan through the production
virtio ring/decoder and registered Seat/Registry, using the existing test
transport. It covers all twelve target expectations, modifier balance before
blur, no frontend Tab/Escape, and a fresh reopened ID. A separate real-decoder
case proves duplicate value1 produces no event, up/down advances held-Alt
cycling, and value2 reaches `KeyState::Repeat`. The recorder replaces UI barriers
only for this component fixture; it is never used by a guest. Run on Spark2:

```sh
CARGO_BUILD_JOBS=2 cargo test -p aluminos-platform-tests --test shell_switching_driver driver_
python3 -B -m unittest discover -s tests/shell-workspace
```

`artifacts/alt-tab/driver-plan03.log` passes the two new Rust fixtures;
`harness-corrected01.log` passes 44 workspace controls. The first test placement
was rejected by dependency policy and is preserved in `policy-corrected01.log`;
the registered fixture now uses the existing architecture integration crate
without broadening layer permissions. This is a source/host correction only:
no guest rerun, native change, image rebuild or equivalence claim follows.

The corrected proposal is an independent `artifacts/alt-tab/corrected02/`
capsule: new `hostrunner02`, `contract02.json` and proposed guest02/once02 paths.
It copies the same verified ELF/source52/cb26/assets4607/fixture80a80 bytes;
no image rebuild or old-capsule mutation occurred. Full contract preflight passes
without QEMU. Contract SHA256 is
`388d619e3d9459ab8864f0180a2dba254e5603065ebb40deb9014d2805c40723`,
host-runner manifest `8804d83d…`, switching module `c08705d1…`;
the shared helper remains `8a462650…`. Final policy passes in
`policy-corrected02.log`. Parent review/release is required before any corrected
guest; only its new owned clock/manifest may then be refreshed.

## Corrected02 bounded ARM Alt+Tab result

The separately released corrected02 guest completed once with QEMU and wrapper
exit 0. It used the unchanged ELF143/source52/cb26/assets4607/fixture80a80/legacy
pins above; only its owned paired clock/checksum was refreshed after certificate,
root/nonce and full-contract revalidation. Executed helper/module/oracle hashes
match the reviewed contract. No rebuild, native change or retry occurred.

All twelve fresh native-focus/current-editor/current-body-overlay gates passed.
Eight finite clear/type episodes proved new keyboard ACKs, selections 0..0 then
1..1 and changed rendered values without post-switch editor clicks. Held Shift
additionally painted `cX` with native modifier1. The trace has exactly sixteen
main-phase plus four reopen-phase Alt/Shift edges, balanced before blur, and
zero frontend Tab/Escape dispatches. Secondary view3/window15 retired; ordinary
browser launch created fresh view4/window111, followed by physical edits after
shortcuts to both primary and fresh secondary. QMP quit produced host-qmp-quit
SHUTDOWN and return acknowledgment; no owned QEMU/fixture process remained.

Ten inspected captures show readable focused `c`/`Source: c` in both views,
shifted `cX`, disappearance of the retired browser, and the fresh empty browser
followed by focused typed content. Original PPMs remain untouched; lossless PNG
format-conversion hashes are in `corrected02/analysis02/capture-provenance.json`.
Raw serial/QMP/stages and result remain at
`corrected02/hostrunner02/artifacts/alt-tab-guest02/`; result SHA256 is
`b0405d34ac38de1978e1332f095e3f94a4b974b2d97dff567bcd34ed8ffd0030`.
`corrected02/analysis02/qualification.json` records executed pins, all focus,
finite-edit and modifier receipts, quit tail, cleanup and evidence hashes.
Initial claim/certificates and wrapper result remain in
`corrected02/authorized-once02{,-result}.json`. The first failed run is preserved.

This qualifies the bounded two-browser fresh-Tab gesture sequence only. Genuine
evdev Repeat, three-window physical MRU and general stability remain unqualified;
it does not close the separate earlier stability failure or the full OS goal.
