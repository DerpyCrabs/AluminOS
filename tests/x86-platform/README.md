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
This is delivery preparation; actual local interaction/media proof is recorded
separately under ignored `target/local-current-desktop/`.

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
