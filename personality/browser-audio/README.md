# Genuine native browser PCM consumer

## Explicit x86 parity preparation

The same unchanged PlaybackStream.cpp compiles for x86 against the recorded
public weak platform factory. No symbol wrapper or replacement mixer is added.
`compile.py --target x86_64` strictly checks the DB target and preserves its
kernel/red-zone/CPU flags. The default remains ARM. `freeze.py --target x86_64`
authenticates the bounded x86 ELF relocatable and explicit hash; cross-target
objects are rejected. Existing callers retain their ARM defaults.

Actual normal object on dedicated Spark1:
`/home/crab/Projects/AluminOS-platform-x86-d72254c1/target/cxx-cache/NativePlaybackStream-x86-normal.o`,
SHA256 e2b68f5f4966a37abdf1f6c199f89dda03168123cc6cfd09ca645f0c4de3ff33.
Adjacent command/provenance JSON records source, compiler and header hashes;
the original x86 compile DB is 618b8a2fed59a45cb8dea27a8329104615532868b4713c422d7e36c5229c60c1.
Its PlaybackStream.h hash 334e012520cd4ebb78ebc075372fb9f329d2a3f612a55553baf7a7cbdc647a33
matches the accepted platform interface. The copied compiler is 4060e277...;
readelf confirms AMD64. Four freezer controls and two compile-selection controls
pass after the explicit x86 freezer regression red. Original busy-period
retention/mutation coverage also passes.

The combined selector now has explicit architecture entry points, retaining
ARM wrappers. Its x86 audio pin is distinct; x86 candidate admission stays
unavailable until the root reviews the separate closure. These are source/object
checks, not actual guest audio/video or combined-case acceptance.

The pinned LibMedia PlaybackStream platform interface now has a native backend.
Original decoder/mixer/provider code and all76 engine/dependency archives remain
unchanged. The separate ARM platform object is frozen by SHA256; it supplies the
weak platform factory documented by the original PlaybackStream.cpp. See scoped
ADR0129 for ownership, worker scheduling, clock and pointer-boundary limits.

Runner/source: spark1, `/home/crab/Projects/AluminOS-platform-d72254c1`, two build
jobs. The2GiB attempt was retained;8GiB qualification was explicitly authorized
only after the parent stopped the user's identified LLM container and confirmed
115GiB available. No consumer VM or source directory was created on Spark3.
The profile uses one vCPU and private fixture TCP18443; no apps backend is used.

## Reproduction

Read-only accepted compile headers/database were copied into `target/audio-cxx`
from the authenticated apps cache; the compiler SHA256 is checked. Compile using
`python3 personality/browser-audio/compile.py --cache target/audio-cxx --output
 target/audio-cxx/NativePlaybackStream.o` (one shell line). The command/provenance
record includes source/header/compiler/object hashes. The accepted archive
bundle is copied byte-identically into `target/cxx-trials/osrasterinterface01`.
The freezer requires an explicit real allocated store on spark1; it preserves
all descriptor/archive/order/hash/symlink/output-outside-store checks.

```
export PATH=$HOME/.cargo/bin:$PWD/target/platform-bin:$PATH
export CARGO_BUILD_JOBS=2
export CARGO_HOME=$PWD/target/cargo-home CARGO_NET_OFFLINE=true
export ALUMINOS_ARM_TRIAL_STORE=$PWD/target/cxx-trials
export ALUMINOS_ARM_BROWSER_CANDIDATE=osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c
export ALUMINOS_AUDIO_BROWSER_MEMORY=8192
export ALUMINOS_AUDIO_QEMU=$PWD/target/audio-qemu-network/build/qemu-system-aarch64
export ALUMINOS_AUDIO_SLIRP=$PWD/target/audio-lib/libslirp.so.0.4.0
export ALUMINOS_AUDIO_PLATFORM=$PWD/target/audio-cxx/NativePlaybackStream-v6.o@a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113
cargo xtask run --target aarch64 --case browser-audio --timeout 120
```

A new object build needs its own exact
hash selection, never a bypass. The recorded private network+sound QEMU SHA256
is37194bd1f3474a2b04fe375e3259ac8d816a690c9a49799f864bd331c4b773ee;
its build uses audio-qemu/build.sh's explicit `enabled` third argument. The old
sound-only and ordinary GPU/network pins remain unchanged. A private copied
libslirp retains its existing8323b74... pin and explicit loader directory.

For the genuine original-platform negative control, unset ALUMINOS_AUDIO_PLATFORM
and set ALUMINOS_AUDIO_NEGATIVE=1. This links the original unavailable platform
hook and must fail the audio gate. The source selection is recorded, not hidden.
The build command removes an inherited `ALUMINOS_AUDIO_PLATFORM_OBJECT` before
choosing the frozen positive object or original-hook negative, preventing a
stale direct-build setting from changing which control was actually linked.
The default profile stays2GiB; only2048/8192 are accepted, with separate exact
board contracts. TLS crates were copied read-only from a known runner into the
dedicated Cargo home after Spark1 DNS download failures; no host DNS or service
configuration was changed to make builds pass.

## Retained actual guest evidence

All paths below are under the dedicated remote source root's target/xtask/logs.
Each retains the exact source manifest, boot image, command, firmware/QEMU hashes,
serial, QMP, actual scanout and host capture. Local transcripts/capture copies
remain under ignored artifacts/platform/.

- 2GiB failure: `run-1793398956708390240-3856790`. Real media page fetched, then
  accepted allocator's256MiB aligned arena request failed:65536pages required,
 61191free. No smaller-profile success is claimed.
- 8GiB original-hook negative: `run-1793399513684221877-3889132`. Real page and
 96044-byte WAV fetched; original LibMedia reports audio output unavailable.
- Initial genuine consumer: `run-1793399786045207551-3904727`. Genuine440Hz PCM
  was produced, but source inspection found ignored target_latency_ms and loss
  of startup samples. Its16532audible frames fail the later stronger extent gate.
  Both the original weaker pass and stronger red are retained.
- Strong GREEN: `run-1793400484784405141-3942612`, boot child
 `aarch64-browser-audio-1793400524816308608-3942612`. Native worker18 submitted
 24480frames, completed24480, and received47920nonzero samples, matching the known
  encoded source's nonzero count. Host capture passes19460audible frames,
  stereo identity and440Hz half-period50.0. Requested100ms priming precedes the
  first data request; playback elapsed time anchors at the first accepted period.
  No sample-value readiness heuristic, decoder/mixer algorithm change or synthetic
  guest tone was introduced. The host serves an actual WAV; the real media path
  fetches/demuxes/decodes it before calling this backend.

Actual engine-owner rejection, stale-token rejection and nonreused tokens are
checked before foreign constructors. The bound callback worker alone may borrow
the device. QMP sends a physical button click only after actual page pixels are
captured. The final capture visibly says Ended and was inspected. Acknowledged
host quit and waveform checks are mandatory; serial success alone cannot pass.

## Regression gates and limits

`cargo test -p xtask` passes on ARM. Standalone ARM checks:
`test-freeze.py` (3 pinned-object cases), `test-period.py` (1000 bounded Busy
attempts retain exactly one callback result, with actual drop-on-Busy mutation
rejected), and `test-capture.py` (full known source accepted; lost start, wrong
frequency, wrong channels, silence and rate rejected). These scripts live here
and are included in the host gate. Generated test inputs/output stay in target/.
The Busy model is not itself a real guest playback result; the actual PCM guest
and standalone driver's Busy/completion gates provide separate device evidence.

One fixed native output and signed16-bit stereo48kHz are supported. The native
clock is an elapsed/accounted-queue estimate, not calibrated physical-speaker
presentation time. Generic mixing, arbitrary hardware/rates and full audio/video
codec parity are not claimed. The following lifecycle run qualifies pause/drain/
replay/resume; pending-data discard and the derp app consumer remain open.

Parent review matched the v6 compiler/object/source and archive provenance,
independently verified the waveform and inspected the real Ended capture. It
also corrected the new contracts' host HTTPS declaration to18443 and added
regressions for that consistency and inherited-object removal. The complete
xtask suite, three object-freeze tests, Busy retention/mutation and six waveform
controls pass on ARM in the separate parent source tree. Coordinator copies and
red/green output are under `target/parallel-arm-integration/browser-audio-review/`.

## Real pause, drain and replay qualification

Set `ALUMINOS_AUDIO_LIFECYCLE=1` for the additional physical-input plan. The same
fixed0.5s WAV is preserved: play fully, replay, physically pause midstream, drain,
physically resume and reach the second natural end. The native worker and stream
are reused. This is not a second synthetic callback source.

Actual ARM8GiB GREEN: frozen run `run-1793401357541051454-3988650`, boot child
`aarch64-browser-audio-1793401392369805817-3988650`. Same worker20 completes three
begin/end cycles at24960/34560/49920frames, all fully retired. Nonzero samples
47920/67088/95840 prove both complete known clips survived the middle pause.
The host verifies38920audible frames and440Hz half-period50.0. All28 actual
captures are retained:021/022 visibly say Paused,023 says Playing after resume,
and027 says Ended. These intermediate rendered states were inspected, alongside
the physical QMP actions and waveform. Original one-play and failed runs remain.

The lifecycle classifier rejects a one-cycle replay, pending device samples,
a second full play masquerading as a midstream pause and lost source extent.
The fixed1clip capture gate is unchanged; lifecycle explicitly requires2clips.
Discard is deliberately distinct from drain in the implementation and staging
contract; pending-data discard/destructor qualification remains separately open.

Parent review also inspected rebased run `run-1793401867749967872-4019486`, child
`aarch64-browser-audio-1793401912556415503-4019486`: same worker20, fully retired
24480/33600/48960frame cycles, two full source clips and38920audible host frames.
Actual captures show Paused then Playing after resume. Its final screendump still
says Playing despite the third native drain; waiting for the actual final Ended
repaint remains a separate UI-oracle correction. Do not transfer frame indices
or visual conclusions from the earlier run. Parent review data is retained under
`target/parallel-arm-integration/browser-audio-lifecycle-review/`.

The classifier now requires ordered begin/end pairs from one nonzero worker,
the negotiated output shape and increasing cumulative counters. ARM negative
regressions reject shuffled events, changed workers/rate and counter regression;
the previous counter-only classifier accepted these. Nine browser harness tests
and nine waveform controls pass after correction. This checks native lifecycle
evidence; it does not substitute for the pending final-render gate.

### Rendered final state and source replacement

The rebased lifecycle run `run-1793401867749967872-4019486` passed native PCM and
waveform gates, but parent inspection found its final display still said Playing.
It does not qualify final visual EOF. The original run's capture indices and
Ended state cannot be transferred to another run. The fixture now derives text
and a semantic color tile from actual media state/events, including after a late
play-Promise resolution. QMP requires a fresh, acknowledged post-final-drain
Ended raster, rechecks the final capture, and the main gate verifies display.ppm.
Persistent Playing, stale earlier Ended and final-raster regression time out in
executable ARM protocol tests; the old controller fails early-quit assertions.
These protocol peers are models, separate from the actual guest proof below.

Fresh actual ARM8GiB GREEN: `run-1793402830570534912-4085254`, child
`aarch64-browser-audio-1793402875028192743-4085254`. Same worker20 retires
24480/33600/48960frames and47920/66128/95840nonzero samples. Host capture contains
38920audible frames at440Hz/50.0half-period. Inspected actual captures012 Playing,
017 Ended,020 replay Playing,022/023 Paused,024 resumed Playing,028/029 Ended;
final display.ppm is Ended. `audio-ended-capture.txt` identifies the independent
post-drain accepted capture. The earlier cache-stale host-controller run
`run-1793402757383298541-4079494` was rejected by the stronger final raster gate
and remains retained; it is not acceptance evidence.

For separate normal source replacement, set `ALUMINOS_AUDIO_TEARDOWN=1` and
`ALUMINOS_AUDIO_LIFECYCLE=0` with the reproduction environment above. Physical
input plays, reloads the media source midstream, waits for native retirement and
close, then plays the replacement. Actual GREEN:
`run-1793402910479612986-4091385`, child
`aarch64-browser-audio-1793402950462712091-4091385`: old worker20 retires9600frames
and closes; new worker311 retires24480frames/47920nonzero samples. Host waveform
passes27244audible frames/440Hz; inspected captures013 Playing,015 Ready after
reload,018 Playing,023 Ended and final Ended. Original decoder/mixer archives,
fixed0.5s WAV and compiled v6 platform object remain unchanged.

This normal engine path drains before destruction; it is not proof of an explicit
PlaybackStream pending-discard call. The earlier intentionally stricter
pending-discard oracle rejected `run-1793402006275215983-4031525`; that data is
retained. Real lower-driver pending-discard flush/reopen is independently covered
in `drivers/audio/VERIFICATION.md`. Full shell/derp media acceptance remains open.

### Lossless encoded input

Set `ALUMINOS_AUDIO_CODEC=flac`, `ALUMINOS_AUDIO_LIFECYCLE=0` and
`ALUMINOS_AUDIO_TEARDOWN=0` for a single encoded-clip qualification. Default is
`wav`; other codec values fail admission. The dedicated audio fixture ignores
an unrelated derp proxy environment, copies the embedded deterministic FLAC into
the invocation, records `https/audio-codec` and serves its actual8805bytes with
`audio/flac` and byte-range support. Fixture provenance is in
`xtask/fixtures/README.md`. It encodes the unchanged known0.5s source; it is not a
synthetic guest callback or a substitute for the normal decoder.

Actual ARM8GiB GREEN: `run-1793403479156197804-4125273`, child
`aarch64-browser-audio-1793403518479552307-4125273`. HTTPS requests record the
actual `/native-tone.flac`8805-byte response, matching fixtureSHA51104a15... .
The unchanged original engine/decoder and v6 platform object deliver all47920
nonzero source samples; worker12 submits/retires24480frames. Host capture passes
19460audible frames, stereo identity and440Hz/50.0half-period; fresh final Ended
pixels and acknowledged quit pass, and the final capture was inspected.

The previous Python fixture fails the new encoded-source selection regression.
Current real TLS tests pass exact WAV/FLAC contents, MIME and valid/invalid ranges;
the Rust caller also passes explicit FLAC with an unrelated dead derp proxy,
and rejects unknown codec configuration before server admission. These checks
are wired into the host gate. This adds one encoded format result, not a general
codec, video or app-consumer acceptance claim. Logs and private encoding data
remain in ignored `artifacts/platform/flac-*` and the dedicated target tree.

Post-shell-integration rebase check on parent555492d:
`run-1793403849316626138-4146975`, child
`aarch64-browser-audio-1793403888916909773-4146975` again passes exact FLAC HTTP
source,24480retired frames/47920nonzero samples,19460audible frames/50.0half-period,
and actual final Ended (independent capture059 inspected). This explicit8GiB,
one-vCPU launch records `-accel kvm`. The affected ARM browser/network suites,
16 input tests, actual retained lifecycle/raster replay and source policy pass.
The new shell feature is not enabled by the audio profile.

Parent review checked the pending-DMA driver against its frozen guest source,
replayed the six discard/reopen records, and independently verified all four
device/lifecycle/replacement/FLAC WAV captures and final Ended renders. The
encoded guest fixture and native bridge match the published sources; the earlier
replacement fixture differs only in whitespace (identical Python AST). A host
FLAC decoder reproduces the original PCM bytes exactly. The source-replacement
classifier now also rejects zero worker IDs, wrong/missing negotiated formats
and impossible/silent sample counters, with ARM red then green controls. Parent
raw review output stays under ignored
target/parallel-arm-integration/media-review/. At that review checkpoint the
pending-discard method and combined shell/derp/video acceptance remained open.

### Explicit public pending-discard method

Compile a separate object with `compile.py --diagnostic-controls`; keep normal
v6 selected for ordinary profiles. The diagnostic object pins the genuinely
decoded stream and exposes one scalar control entry. Its first physical `d` key
calls the public `discard_buffer_and_suspend()` promise. The test deliberately
defers routine TX acquisition at that request, so discard must handle a real
unacquired period. This controls ordering; it replaces no callback data/status
and makes no physical-speaker timing claim. After resolution, physical pause,
`f` to release the test pin, normal source reload, close and genuine replay follow.

Set `ALUMINOS_AUDIO_CONTROL_TEST=1`, lifecycle/teardown flags0, codec=flac, and
select the diagnostic object explicitly by path@SHA. It uses separate
`test-browser-audio-controls[-large]` features on the existing oneCPU contract;
no ShellAudio or normal profile behavior is enabled. Kernel test-only boundary
adds exactly2 unsafe sites (extern declaration/call), budget12->14; engine role,
foreground CPU and no State borrow/mask authenticate the call. See ADR0129.

Object `NativePlaybackStream-controls-v2.o` SHA256:
`bf3f591474b2718bb3e042c7e043c357069729fadfe9b72b8417635707ea5090`.
The normal object rebuilt without the diagnostic flag is byte-identical to v6,
SHAa993ca7b... . Exact compiler/header/source/flag provenance is archived beside
both objects. No accepted engine/dependency archive was changed.

Actual matched ARM red/green source manifests differ only in
`kernel/src/browser_audio.rs`. Old stop-before-release bridge RED:
`run-1793404946959793241-15234`, child
`aarch64-browser-audio-1793404986799426303-15234`: real decoded stream, public
request, pending=1/5280frames, no promise resolution; bounded30s host timeout.
An initial scheduling run `run-1793404608606304138-4189857` resolved with pending=0
and was correctly rejected as pending-discard evidence; it remains retained.

GREEN: `run-1793405048511096527-21746`, child
`aarch64-browser-audio-1793405087670842284-21746`. Worker12 enters pending=1 with
5280frames, native flush retires5280, then the public promise resolves. The test
pin releases; worker12 closes; new worker226 replays24480frames/47920nonzero
samples. Host waveform passes23742audible frames/440Hz/50.0half-period, independent
post-drain capture023 and final Ended were inspected, and QMP quit is acknowledged.
The control classifier rejects missing/duplicate/rejected/out-of-order controls,
nonpending discard and incomplete genuine replay. Raw local logs remain under
`artifacts/platform/audio-public-discard-*` and the dedicated remote frozen runs.
This qualifies the explicit method in its diagnostic interleaving; normal HTML
reload still drains before destructor. Combined app/video acceptance is separate.
