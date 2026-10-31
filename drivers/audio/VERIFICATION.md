# ARM native PCM platform gate

Scope: direct native Playback trait and virtio-snd output, not browser media or
whole audio/device milestone acceptance. ADR0126 passed scoped parent review.

Runner: spark1 (`spark-13c3`), aarch64, two build jobs, 512MiB/one-vCPU KVM.
Dedicated deployed source: `/home/crab/Projects/AluminOS-platform-d72254c1`.
No personal services restarted, no other source or runner trees modified.

Commands from that remote checkout:

```
export PATH=$HOME/.cargo/bin:$PWD/target/platform-bin:$PATH
export CARGO_BUILD_JOBS=2
cargo test -p aluminos-virtio -p aluminos-display -p aluminos-audio
cargo test -p xtask --test launch
python3 scripts/test-audio-capture-regression.py
export ALUMINOS_AUDIO_QEMU=$PWD/target/audio-qemu-3/build/qemu-system-aarch64
cargo xtask run --target aarch64 --case audio --timeout 120
```

The sound model first failed with the missing sound module; four final sound
regressions cover state/order, exact PCM bytes, invalid periods, restart after
release, timeout retention, short PCM_INFO and device error responses. Capture
negative controls reject silence, wrong rate/channel count, identical channels
and wrong tone. Launch checks reject another device/backend or unreviewed audio
options. Bootstrap source policy passes. No unsafe budget increase; the three
new Rust files have zero budgets.

Actual guest GREEN: frozen run
`target/xtask/logs/run-1793397331678848172-3759282`, boot evidence child
`aarch64-audio-1793397351684335909-3759282`; full source manifest, command, hashes,
serial, QMP, checked panel scanout and clean quit preserved. Guest uses the native
trait and reports 11520 submitted stereo48kHz frames in24 completed periods.
`build/aarch64/audio/audio.wav` contains10584 resampled stereo44100Hz frames,
479 zero crossings of the1kHz tone and opposite channels within8LSB. The separate
host verifier checks actual samples; this is not a serial-only sound test.

Retained failed guest runs under target/xtask/logs:

- `run-1793396893161018875-3721632`: cold claim denied because firmware had
  enabled bus mastering. Fixed by a separate typed sound idle/reset handoff.
- `run-1793396964543003237-3726137`: byte-wide queue access rejected by the
  native aligned scalar adapter. Fixed by aligned U32 payload access.
- `run-1793397013758500102-3729490`: strict PCM_INFO completion rejected QEMU's
  four-byte used length. Private QEMU correction described in audio-qemu README
  and ADR0126. Driver validation remains strict.

Local failed/successful command logs and copies of the WAV/green boot evidence
are under ignored `artifacts/platform/`. Remote source/build/proof archives stay
in the dedicated tree. Nothing was deleted to improve the acceptance claim.

## Actual inventory and necessary gaps

The audio launch's QMP query-pci returns five functions, archived under remote
`target/audio-inventory/pci.json` with exact argv. This inventory-only replay was
paused before boot; it is not an extra guest behavior test.

| PCI identity | Function | Native support |
| --- | --- | --- |
| 1b36:0008 | QEMU PCIe host bridge | ACPI/ECAM enumeration |
| 1af4:1052 (two) | keyboard and tablet | Existing input drivers; real ARM input interaction gate passes |
| 1af4:1059 | sound output | New bounded PCM playback; actual WAV gate passes |
| 1af4:1001 | boot virtio block device | Firmware boot media only; no native block/filesystem driver |

GPU profile instead includes1af4:1050; its dynamic resize and damage gates are in
`tests/virtio-gpu/PLATFORM-SPARK1.md`. Browser network profiles add1af4:1041 with
existing native networking. Fixed PL011/GIC/timer platform devices are separate
from PCI and retained through ACPI admission.

Block persistence is not required by current derp server file flows: the host
backend owns those files. No unused block/USB/NVMe controller was added. At this
initial standalone milestone, asynchronous backpressure and browser PCM/codec
integration were still open; the later sections and consumer README record
subsequent qualification. Native block persistence, sound capture, arbitrary
hardware/rates and generic mixing remain open. The trait has one backend; a
second audio backend/conformance milestone is not claimed.

The later explicit BrowserAudio contract combines GPU, network, two input
functions and sound with the firmware boot block/host bridge. The real
ARM guest at that parent555492d checkpoint reports seven PCI functions and
exercises actual GPU scanout, physical input, authenticated HTTP and decoded FLAC playback. Exact
launch and source evidence: `run-1793403849316626138-4146975`, child
`aarch64-browser-audio-1793403888916909773-4146975`. It uses KVM, one CPU and the
explicitly authorized8GiB memory profile; the earlier2GiB failure is retained.
The shell feature and full derp app/video consumer are not qualified by that
browser diagnostic. That checkpoint added no combined ShellAudio admission;
the later explicit desktop/media profile is recorded below.

## Nonblocking periods

`QueuedPlayback::try_write_period` returns immediately after bounded DMA copy /
publication, or Busy without touching the pending period. `poll_period` returns
None until used-ring acquisition and exact status validation. Completion reports
frames and the device latency hint; that hint is not an audible clock. RELEASE
cannot reclaim a pending period. The synchronous compatibility method wraps this
API; browser integration must use the queued interface and cooperative scheduling.

The missing-API red is retained in local `artifacts/platform/audio-async-red.log`.
Six ARM sound tests pass, including pending ownership/backpressure and reuse only
after completion. Real ARM512MiB guest exercises Busy on every queued period,
polls completion, and again passes the actual stereo WAV checker and panel/quit
gate. Frozen run `target/xtask/logs/run-1793398059955089077-3800615`, boot evidence
`aarch64-audio-1793398080006434491-3800615`; command log is local
`artifacts/platform/audio-async-guest.log`. No engine-owner spin wait is required
by the queued API. At that checkpoint the genuine browser consumer was still
being implemented; later consumer and combined-app evidence is linked below.

Parent review verified the async run's trait/driver hashes against `55a92b9`,
read its clean panel/QMP result and reran the actual WAV verifier on ARM. A
supplemental review found that compatibility `Playback::end` sent STOP with an
unacquired period, then failed RELEASE, leaving a non-retryable stopped state.
It now returns Busy before changing device state. The new regression fails with
Device before the fix, then checks completion acquisition, successful end and
restart after the fix. All seven sound tests pass on ARM spark-2 in the dedicated
`~/Projects/AluminOS-parent-driver-review`, using a fresh target directory:
`cargo +nightly-2026-10-26 test -p aluminos-virtio --test sound --target-dir target/async-end-green`.
Coordinator red/green data: `target/parallel-arm-integration/audio-async-review/`.
This added error-path test is model evidence; the raw guest run above predates
the Busy preflight and covers the normal acquire-before-end path.

### Pending-data discard

The actual STOP-before-poll diagnostic found that a stopped device may retain
TX until RELEASE flushes it. Refusing ordinary release while TX is driver-owned
is correct for drain, but cannot implement discard. The new explicit
`Driver::discard` keeps all DMA owned, sends STOP/RELEASE, then requires the TX
used status before allowing Idle/reuse. A completed RELEASE without pending TX
completion fails and quarantines the device; completion does not imply audibility.
The native PlaybackStream bridge uses this operation for discard. No new raw
pointer or unsafe site is introduced.

Real ARM512MiB red: `run-1793402467944224670-4059816`, child
`aarch64-audio-1793402488259243338-4059816`. Tone retired, STOP returned, and pending
TX remained after the bounded1s wait. An earlier30s timeout is also retained at
`run-1793402369732728026-4053878`. GREEN:
`run-1793402527075727335-4064417`, child
`aarch64-audio-1793402546664065513-4064417`: six pending STOP/release-Busy/flush/
acquire/release cycles, then successful reopened output. The host WAV check passes
11025frames,480crossings and stereo identity; the extra probe data is silence.
The same sound-only private QEMU pin and two-job limit are preserved.

Reproduce in the dedicated Spark1 root with the documented Cargo environment:
`ALUMINOS_AUDIO_QEMU=$PWD/target/audio-qemu-3/build/qemu-system-aarch64 cargo xtask run --target aarch64 --case audio --timeout 30`.
All nine ARM sound tests pass, including device-held-until-RELEASE completion and
missing-completion quarantine. Logs remain in local ignored
`artifacts/platform/audio-stop-pending-diagnostic-red2.log`,
`audio-discard-guest-green1.log` and `audio-discard-tests-green.log`.
This proves real device discard and native wiring; explicit PlaybackStream
pending-discard control/destructor coverage is a separate consumer gate.

## Reviewed combined desktop/audio inventory

The later explicit [browser-desktop-media profile](../../board/qemu-virt/browser-desktop-media-profile.md)
uses one KVM CPU and 8192 MiB on the allocated Spark1 tree. Its actual handoff02
run `target/xtask/logs/run-1793409800954704877-299686/`, child
`aarch64-browser-desktop-media-1793409845447678181-299686`, reports one PCI root,
one bus and seven functions. The frozen argv names modern virtio GPU, keyboard,
tablet, sound and network functions; firmware boot block and the host bridge
complete the inventory. The guest confirms both modern input functions. Exact
argv-derived inventory and serial lines are retained in ignored
artifacts/platform/combined-audio-handoff02/platform-inventory.json.

The actual combined guest exercises GPU composition, physical pointer/keyboard,
authenticated host media delivery and genuine decoded native PCM. Physical
Ctrl+W closes an audio app during playback; its old PCM worker discards, retires
and closes before the FIFO barrier permits native removal. The restored library
scanout matches retained browser pixels. Ctrl+Shift+T reopens the same AppWindowId
with a fresh ViewId and new PCM worker, which plays the full host WAVE. Parent
review `f819b09` additionally rejects audio retirement after FIFO/native removal;
the real run satisfies the stricter order. Exact typed identity, device counters,
waveform, rendered output, controls and limitations are in
[the combined qualification record](../../tests/desktop-media/README.md).
This is scoped audio-window handoff evidence, not general app/UI acceptance.

Video remains a real red in the same hardware class: H.264/AAC exists in the
frozen codec closure, but planar decoded video has no reachable CPU YUV
presentation path in the accepted LibGfx/Skia call chain. A standalone public
matrix helper does not repair that call chain. No new GPU/controller, replacement
decoder, strong-symbol wrapper, modified archive or new active candidate was
introduced. A source-level CPU-port candidate requires separate approval.

Host-owned Derp file operations still require no native block persistence.
Native persistent storage, sound input, arbitrary rates/hardware and general
mixing remain unsupported. No unused controllers were added. The explicit
combined case still reports unverified while moving video is missing; broader
normal-text, clipboard and IME acceptance are separate integration gates.
