# Memory05: matched runtime/allocator experiment

Status: one reviewed eager/reserve pair completed; **both remain unqualified**.
The parent released the exact source/candidate/plan after its runtime20 gate.
No repair, retry, source switch or extra matrix occurred. Memory04's eager OOM
and reserve Loading-editor stall remain failed/unqualified; this new experiment
neither reruns nor relabels them or establishes the old stall's cause.

Both explicit candidates are in Spark1's owned store
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/memory05-inputs01`:

- Eager: `contextinitialized-runtime01@cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411`.
- Reserve: `contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d`.

The eager input is a read-only copy of the parent's Spark2
`AluminOS-presentation-handoff-20261031/target/gc-runtime-store01` candidate.
Its initialized JS callers and presentation changes are inherited intact;
the original collector remains uninstrumented. Its entire libc equals d931
(`0af526d99a3e02f3c734ee4f90c278b325d12c54afbd5e8e3563796b5b5d6839`).
The reserve recipe authenticates d931 and a809, then replaces only libc
occurrences 421/422 (`rpmalloc-rpmalloc.o`, `rpmalloc-native.o`). All 426 member
names/order, 424 other member payloads and 77 other cb26 runtime leaves remain
identical. Only the archive symbol index is rebuilt with pinned LLVM ar.
Descriptors remain unaccepted and defaults unchanged.

Raw proof/commands: `target/memory05-composition01/` and the derivative's
`reserve-runtime-composition.json`. Standard freezer receipts for both inputs:
`target/memory05-freeze01/`. Five composition controls pass in
`target/memory05-compose-controls01.log`; four affected ARM admission/forwarding
executions and the new Rust pair-admission control pass in
`target/memory05-{arm,xtask}-candidate01.log`. The unchanged d931/a809 default
contract also passes in `target/memory05-xtask-default02.log`; the earlier
zero-test filter receipt is retained as `default01`. No shared `main.rs` edit
is needed.

## Observed pair

Both builds use source `9ed43bee9a84d493dff1b9b505690f1987ba0bb5`, full source
manifest `9bab15c3e974d60ba027d0f6e18ed5be9407608c830a2c377603feb3f6455877`,
and reviewed immutable plan
`ce37d13007d69a14f212207f15df60de3a9121e19f6c169754d3ddf67d3b4850`.
Source was verified before each two-job build. Actual build inputs differ only
in libc occurrences 421/422; all other 77 leaves match. Both use legacy idle,
one KVM CPU, 8GiB, actual 1920×1080 extent/paint gates and byte-matched fixtures.

| Arm | Passed / required stages | Outcome |
|---|---:|---|
| Eager cb26 | 6 / 11 | OOM during audio loading; later guest stages fail and workflow cleanup is partial. |
| Reserve 099c | 8 / 11 | Clipboard copy, Google launcher qualification and workflow cleanup block. No observed native OOM/fatal. |

Both pass initial/second Library, Source browsing, geometry/focus, PNG
open/rotate/original/reopen, and text display/exact save. Both saved the exact
38-byte original-plus-`ux saved\n` document; its rendered text was inspected.
Eager then records three failed 65,536-page/256MiB aligned backing allocations,
followed by `ByteStringImpl.cpp:52` slot verification failure. This is a native
OOM control, not a 256MiB string claim or a host/helper admission failure.

Reserve additionally passes the existing waveform gate and ordinary HTTPS
browser. The audio capture shows 4/4 seconds and the end-position thumb; the
existing live-prefix qualifier records 176,117 frames and stereo error1. No
additional waveform collection was run. Clipboard copy does not complete:
native `clipboard-set view=13 count=1 cut=false accepted=true` is recorded, but
there is no clipboard-read receipt, file-job POST or copied/moved host payload.
The matched old frontend contains `hasFileClipboard` but no `readFileClipboard`
or `completeFileClipboard`; its paste contract needs separate Apps review.

Google never reaches URL injection: the inspected capture visibly contains the
launcher and populated previous URL, but the frozen colour-row oracle splits
the field into 17/1/1/13-row groups and requires one group of at least20 rows.
This is a helper false negative, not an observed Google/network failure. The
prior blocked stage conservatively marks window order uncertain, so seven
workflow closes are blocked. These failures are retained; nothing is relabelled
passed and no further guest follows this pair.

Both wrappers exit0, which is not workflow acceptance. Separately, both bounded
diagnostics succeed through the existing owned peer, QMP quit is acknowledged,
QEMU exits0 without forced termination and both owned host services are reaped.
The first between-arm bindability check passes. No QEMU remains running.
Peak host QEMU RSS is 8.204GB eager / 2.577GB reserve over different 55.54s /
156.63s observation windows and completed workloads. These are descriptive
resource observations, not a matched-stage speed, guest-heap or leak claim.
Sampler maximum proc-read wall times, including scheduling delay, are 138.35ms /
92.36ms; capture and qualification costs remain separately recorded.

Raw builds, actual source snapshots, prelaunch delta receipts, all eleven stage
outcomes, actions, serial/QMP/HTTP, captures/WAV, accounting and cleanup are in
`target/memory05/`. `comparison.json` rejects both arms. Independent reduction
is `report01/`; lossless capture conversions and clipboard/launcher diagnostic
receipts are `review01/`. Build/run argv and authorization remain separate from
the unchanged precollection `plan.json` (whose staged status is historical).
Eager kernel SHA256 is
`890a70af509c4ba4e1b3bc950a8db4192e1060f470bb81721d18d37b6ad36f49`;
reserve is `0affdd6ac55db5b2cc37a5f2ce4acf287a0eebd73d71d9b34ec21ba2d9661a6d`.
Replay without a guest using the frozen source:
`python3 -B target/memory05-source01/source/tests/desktop-ux/report.py target/memory05/eager target/memory05/reserve --output target/NEW-MEMORY05-REPORT`.

## Predeclared workflow (executed once)

The review source snapshot and complete argv/pin/fixture plan are retained in
`target/memory05-source01/` and `target/memory05-stage01/plan.json` on Spark1.
Before each future build, verify the working checkout against that immutable
manifest; both actual xtask build snapshots must match it. A changed source
requires a newly reviewed plan, not an update to an in-flight comparison.

Freeze one reviewed source snapshot, helper set and shell assets for both arms;
record its commit, full manifest and exact image/closure/tool/firmware/QEMU/slirp
hashes before collection. Build both with the existing ARM helper, two jobs,
legacy idle, one KVM vCPU, 8192MiB and the same native capacities. The only
runtime difference must remain the proved two libc members. Do not substitute
the old d931/a809 images, diagnostic collector or a different C++ candidate.

Use a fresh clone of the same recorded normal backend/frontend and fixture
recipe for each arm, in fixed eager/reserve order. Preserve original payloads,
normal v6 audio, input pacing and all existing per-run TLS/nonce/clock/VARS
policies. Shared data must be byte-identical before launch; edited fixture
state cannot carry into the next arm. Existing personal services stay running.

Require actual 1920×1080 initial extent and the strict current painted-shell
overlay/raster gate before the first launcher input. Initial extent is not a
mode generation. Keep the existing real Page/native-extent and changed-mode
fresh-tail checks; no dimension-only fallback or input retries.

Run the complete default workflow without `--stages`: initial Library, second
Library, Source browsing, geometry/focus, PNG open/rotate/original/retire/reopen,
text open/edit/save, full audio waveform attempt, clipboard copy/move, ordinary
HTTPS browser, independent Google and ordered cleanup. Every selected stage
must pass; blocked/skipped/unsupported stages are failures, even if later
independent stages continue. Preserve exact changed host bytes and target-view
pixels/ACK/HTTP proof. An OOM, guest fatal or indefinitely Loading editor cannot
qualify. No RAM increase, threshold adjustment or selective replacement run.

Retain serial/QMP/HTTP, all captures/WAV, process/vCPU/RSS samples and sampler
cost, live-view/lifecycle receipts, full plans/commands and failed attempts.
On failure, use only the existing owned Session peer's bounded diagnostic
before teardown; a diagnostic error is retained, never repaired by a second
QMP client. Reap only owned processes and preserve their cleanup receipts.

This legacy-idle memory experiment does not qualify default activity idle,
first-glyph latency, extended media controls/video, persistence or Linux-relative
performance. The remaining idle/default gates are audited in
[IDLE-IMPLEMENTATION.md](../desktop-media/IDLE-IMPLEMENTATION.md#remaining-default-admission-gates).
