# x86 device parity checkpoint

## Explicit persistent local desktop

`ALUMINOS_LOCAL_DESKTOP=1 cargo xtask build --target x86_64 --case
browser-desktop-media` selects only the separate native-host delivery contract
and `test-browser-local-desktop` feature. Normal run/test/demo profiles remain
unchanged. The build still requires the separately pinned x86 CPU candidate,
normal PCM object, authenticated compiler inputs and real backend/assets.
The native emulator is x86-host binary cea772a1…, distinct from ARM-host6590…;
the chosen guest CPU/clock remains the qualified one-CPU system-TCG profile.
KVM availability in the emulator is not a claim of KVM guest qualification.

The desktop retains fresh launch-clock admission and checked timestamp addition,
but later reads do not expire at the diagnostic browser450s horizon. Legacy
network300s and browser450s tests retain their exact limits. The same seven
clock controls pass in legacy, browser and local-desktop configurations, and
two host controls enforce build-only selection and unchanged guest hardware.
Actual local delivery records are under ignored `target/local-current-desktop/`.
The native-host GUI is running from `target/lq-1793441490250896549/`, with the
current shell, normal app assets and explicitly selected CPU-video candidate.
It uses PipeWire and the dedicated owned backend/HTTPS fixture, not the old
four-CPU compatibility VM. That old VM was retired with acknowledged QMP quit.
The current QEMU PID is recorded in `processes.json`; generated launch commands,
fresh-clock/pristine-VARS provenance and PNG captures remain with the run.

The first GUI attempt exposed a real large-output bug at2366x1273: GPU attach
rejected the raw page-entry count before its existing adjacent-range merging.
The command limit now applies to the encoded ranges; all original mapping
validation, command capacity, fences and immutable backing ownership remain.
The regression first fails for4097 adjacent ranges, then passes alongside the
exact2046-range boundary and2047 nonadjacent rejection. All21 GPU controls pass.
The affected rebuilt GUI now presents that actual2366x1273 output and a
populated library. Native QMP PNG captures are used: this QEMU's PPM exporter
writes row padding at that width, so its malformed/skewed PPM captures are
retained as an export failure rather than guest-rendering evidence.

The prior local headless smoke rendered the real library/media rows and CPU
video, including new HTTP after the ordinary diagnostic clock horizon. Its
media-close request did not produce the retirement marker; this remains a
failure in `target/lq-1793440388539429866/local-smoke-result.json`, not a full
combined pass. The strong BrowserAudio extent failure below and the second
x86 directory readiness failure also remain open. User-requested goal pause
does not imply full x86 feature acceptance. The running GUI and its required
owned backend/fixture are deliberately retained for use on this desktop.

The user's x86 parity continuation supersedes historical ARM-only admission.
This branch starts at reviewed main `7fd2d73` and excludes experimental native-idle
and shell-bootstrap work. Legacy idle remains unchanged. No new unsafe code,
native interface, filesystem, process or address-space boundary is introduced.

The modern 1042 test disk now has distinct Q35 contracts for read/write,
read-only and three injected-observation negatives. Existing virtio DMA/Busy,
strict completion and sticky quarantine code is shared unchanged. The native
claim excludes the transitional 1001 firmware boot disk. x86 authenticates its
own retained OVMF source excerpt; its ExitBootServices reset source hash equals
the ARM excerpt, rather than assuming a new disk was never used by firmware.

Five real x86 guests passed on the assigned Spark1 ARM host, using Q35/TCG,
one CPU and 512MiB: `block`, `block-ro`, `block-short-used`, `block-bad-used-id`
and `block-timeout`. Every guest observed initial/reset status 0 and exited 33
without timeout. Read/write verified first and last sector, invalid/overflow
bounds, Busy ownership, sector 17 write completion and reread. Independent host
comparison checks all 65536 bytes: exactly sector 17 changes for read/write and
no bytes change in the other four disks. The injected metadata/timeout cases
qualify driver rejection after real DMA observation; they do not claim genuine
QEMU corruption. Retained frames are unchanged on sticky failure. Boot image
hashes are preserved and checked by the harness.

Remote source/output root:
`spark-1:/home/crab/Projects/AluminOS-platform-x86-d72254c1/`.
Raw logs are in `artifacts/x86-platform/`; `block-proofs.json` binds all five
boots, serial, QMP, image/firmware/emulator/ROM hashes and host-image checks.
Its SHA256 is
`45f751170a024f48e9950e532a5c58ebdd77bd3dfd6bb98cdf8c90cea58daa55`.
The first successful read/write boot is
`target/xtask/logs/run-1793432742258211295-1559692/x86_64-block-1793432761615031589-1559692/`.
Reproduction in that dedicated source uses nightly2026-10-26, two build jobs,
the existing private Cargo cache and explicit
`QEMU_DEADLINE_ROOT="$PWD/target/emulator"`:

```sh
cargo +nightly-2026-10-26 xtask run --target x86_64 --case block --timeout 120
```

The pinned host-AArch64 QEMU hash `f5f28341` and official OVMF `ad23261d`/`5d2ac383`
are authenticated before launch. This is real x86 guest functional evidence;
desktop-host KVM and its independently pinned emulator remain parent-owned.
The earlier attempt failed before VM spawn because general source-snapshot
metadata no longer matched the historical ROM manifest. ROM freezing now uses
the existing dedicated ROM helper, restoring the exact ec54e007 pin without
changing ROM bytes or relaxing the general source snapshot policy. Executable
metadata, changed-ROM and symlink controls cover this fix; the failure remains.

Host red/green coverage rejects old ARM-only block admission and the old ROM
schema. Nine block/ROM tests plus explicit-target CLI coverage pass locally;
the existing ARM block/profile tests remain green. The explicit x86 BrowserGpu
profile additionally admits one CPU/8GiB with Q35, modern GPU/input/NIC and the
unchanged `6ad09891` emulator/OVMF handoffs. Its 19 launch controls pass after a
512MiB-vs8GiB regression red. This profile is admission only at this checkpoint;
actual shell/mode, PCM/PlaybackStream and CPU-video consumer gates remain open.
No ARM candidate, archive, firmware pin or launch contract changed.

## Primitive GPU modes

The standalone GPU diagnostic initially failed x86 compilation because it used
the SMP-only x86 CounterReader constructor. The audio diagnostic had the same
omission. Both now use the existing typed Host clock through a short call;
no SMP enablement, new counter constructor, architecture timer policy or unsafe
code was added. The actual compile red is retained in gpu.log.

GPU03 completed the real Q35/TCG512MiB one-CPU panel/fence check. Its frozen boot
is `target/xtask/logs/run-1793434210257162000-1649286/x86_64-gpu-1793434229998660319-1649286/`.
The explicit `scripts/test-gpu-mode.py BOOT artifacts/x86-platform/gpu-modes02
--target x86_64` then exercised actual VNC changes to800x600,1280x720,640x480
and1024x768. Every fence acknowledgement and every RGB scanout pixel passed,
followed by acknowledged QMP quit and exit0. These are driver tests, not shell
Page viewport or application/media acceptance and not performance comparisons.

The helper's default remains ARM/KVM. Its explicit x86 profile requires the
matching executable, Q35/TCG, CPU options, one CPU and512MiB. Replay uses only
the frozen pristine x86 VARS template (5d2ac383), never previous guest-written
VARS. Two profile controls and four firmware/import controls pass, including
crossed targets/options and changed/missing/symlink templates. The previous
mode01 preflight rejected an incomplete deployment before VM spawn; source
rsync now anchors /artifacts and /.cache exclusions at root while excluding
target at all depths. GPU03 freezes the required nested firmware input rather
than changing an existing frozen source or adding a fallback.

`artifacts/x86-platform/gpu-modes02-proof.json` SHA256
ca11caa53cf00a52deeadcb7a7dff1fca0b9e36f76cddac4888814a299c60731
binds raw captures, serial/QMP and executed helper/main hashes, authenticated
against the frozen source manifest. Original failures remain retained.

## Native sound-device gate

The explicit x86 Audio case uses the separately reviewed659080b6 emulator,
canonical ALUMINOS_AUDIO_QEMU_ROMS and unchanged ec54e007 ROM manifest. The
existing ARM launch inputs/defaults stay unchanged. BrowserAudio has distinct
Q35 contracts for2GiB/8GiB, with the native endpoint at18443. The hardware-only
Video mapping uses the x86 AudioLarge contract; the separate8GiB combined
contract uses18444 and the exact normal x86 PCM object. Video/combined candidate
selection parsers remain parent-owned and closed at this checkpoint.

Actual one-CPU512MiB x86 Audio boot:
`target/xtask/logs/run-1793434822529056603-1680670/x86_64-audio-1793434842110260835-1680670/`.
The real virtio-snd owner completed24 tone periods and six STOP/pending-release
Busy/discard/reopen cycles. The rendered panel check and QMP quit passed.
The independent host WAV check passes:11025 stereo44100Hz frames,10440 audible
frames, maximum absolute channel sum1 and480 crossings. This is a native device
test using a generated diagnostic tone; genuine PlaybackStream decoder callback
and CPU-video consumer qualification remain separate unfinished gates.

Raw data and source/image/firmware/QEMU/ROM identity remain in the dedicated
runner. `artifacts/x86-platform/audio-device01-proof.json` SHA256 is
26a0edae5153254934bba9200d7b3ca2b23977e0f6bafccf64774623a32f6cbb.
Twenty-one closed launch tests pass after the x86 ARM-only admission red.
Source policy also registers the parent's new x86 input path helper/tests at
their actual zero unsafe count; its initial missing-registration failure is
retained. No production unsafe allowance is increased.

## Aligned owned virtual placement

The real8GiB shell gate reached the unchanged owned-view smoke and rejected
its262144-byte alignment request. x86 Layout previously admitted only4096.
The numeric arena now uses the closest ARM reserve_aligned implementation,
including exact extents, bounded prefix/suffix splitting, reusable tail padding
and failure without consumption. Its existing release/coalescing is unchanged.
The x86 owner accepts validated power-of-two virtual alignment and forwards it
to that arena. Physical backing is not rounded or claimed aligned by this API.
MAX_PAGES, journal bounds,4KiB mapping policy, runtime publication/retirement and
unsafe counts are unchanged; no probe is skipped or weakened.

Three new virtual_reuse regressions first fail because reserve_aligned is
absent, then pass with the existing four tests. They cover exact extent/reuse,
live-range exclusion, metadata exhaustion, invalid geometry and checked-add
overflow without losing the original reservation. The full memory suite and
source policy pass. Raw red/green/full logs are retained under local
`artifacts/x86-platform/aligned-*.log`. Actual hardware-owned smoke and browser
consumer qualification remain required after this source checkpoint; the shell
lane owns its next real8GiB gate. This adds numeric placement, not new mapping
authority or block-page policy.

## Bounded genuine consumer terminal: RED, development paused

The final normal BrowserAudio gate ran once on fixed4eb9d04, original x86
closure, authenticated normal e2b68f5f backend and659080b6 emulator, one CPU/8GiB.
It completed the real aligned owned smoke and genuine native audio callback.
The process terminated in75.616s including build; QEMU quit/exit0 was clean,
but the launcher returned1: the unchanged strong WAV extent check counted16920
audible frames, below its required greater-than19000. No repeat, new experiment,
threshold change or consumer implementation change followed.

Frozen boot:
`target/xtask/logs/run-1793435809222142713-1730221/x86_64-browser-audio-1793435852723159671-1730221/`.
Raw invocation/selected environment and terminal diagnosis are under the dedicated
runner's `artifacts/x86-platform/browser-audio01/`. Normal reproduction is the
explicit x86 `browser-audio` case with8192 memory, normal object selection,
paired ALUMINOS_X86_CXX_ENTRY_ROOT/ALUMINOS_X86_CXX_BRIDGE_OBJECT and the reviewed
audio executable/ROM/slirp inputs. All ambient ALUMINOS selectors were removed
before setting those inputs; no ARM candidate or idle experiment was consumed.

Worker14 reported begin48000Hz/stereo and end26400 submitted/completed frames,
41658 nonzero S16 samples. The actual server logged200/96044 bytes for the WAV.
Its exact frozen generator reconstructs24000 stereo frames at48000Hz,47920
nonzero samples, SHA256 be25c123f818d7a1c3911cdd6eb2b0b2db9ea387e14c11f894da7cd8f91cfd56.
That source hash is reconstructed from the frozen served function; a separate
TLS body hash was not captured. The pre-device nonzero deficit is already6262
samples; its exact decoder/mixer/callback cause is unresolved.

The host WAV has24255 frames at44100Hz, matching the resampled duration of26400
submitted frames. It has19170 nonzero frames,16920 above the checker's1500
amplitude threshold, median half-period50 and maximum channel-sum error1.
First/last nonzero indices are1/22932. A3762-frame interior zero span lasts85.306ms;
the final1322 zero frames last29.977ms. Final scanout visibly shows Ended and its
green event indicator. Rendered Ended does not establish full media playback.

Completion is distinct from playback: the driver parses latency_frames, but the
native adapter does not report it and this run captured no per-completion latency
scalar. The pinned QEMU active path publishes used after AUD_write accepts the
buffer and reports remaining buffer bytes, normally0, rather than host voice
latency. Default mixing retains inactive nonempty voices until drained; RELEASE
flushes pending virtio messages and does not close the voice. The pre-device
signal deficit/interior gap makes a STOP-tail-only explanation insufficient,
while these aggregate records cannot exclude every additional backend loss.
The parent owns the bounded consumer-bug follow-up; no partial promotion follows.

Strong proof JSON SHA256:
afca4bdbf8e1c5b3ba768c28613dcdab19f6d436a8bba9661519ce95349bf3fb.
It binds source, object/input manifests, WAV, requests, QMP and final rasters.
The legacy result.txt records the earlier pre-WAV pass; the final command's
exit1 and failed strong checker are authoritative. terminal-audit.json confirms
zero owned VM/fixture/backend processes and no listeners on18443/18444. The
platform lane is paused; the parent retains CPU-video/combined qualification
and final desktop launch. ARM defaults and legacy idle remain unchanged.
