# Current-source x86/KVM display qualification

The scoped shell/display/input gate passes on mind. This qualifies physical
output negotiation, two browser views and the shell; it does not qualify a
combined application/media lifecycle or host GTK scaling.

## Configured device inventory

The `browser-gpu` Q35 profile needs the following existing paths. Its actual
QMP inventory is retained in `kvm-modes05/qmp-preflight.json`, alongside the
exact argv and the guest's native PCI/device admission records in serial.

| Configured device | Native path and acceptance scope |
| --- | --- |
| Modern virtio GPU (1af4:1050), scanout 0 | Fenced 2D transfer/flush, retained backing, display events and separate cursor queue; actual mode/render gate below |
| Modern virtio keyboard/tablet (1af4:1052) | Complete input reports and normalized absolute coordinates; actual pointer, key and release delivery below |
| Modern virtio network (1af4:1041) | Existing typed network service; actual authenticated HTTPS fixture loaded in both browser views |
| Transitional virtio boot disk (1af4:1001) | Firmware/loader use only; not claimed as runtime storage |
| Q35 bridges, ICH9 and COM1 | Existing ACPI/PCI discovery and board-owned SPCR/16550 console; no blanket driver claim |
| Virtio sound / modern block test disk | Separate profiles, absent from this GPU gate; existing sound controls pass, and [the disposable block KVM gate](KVM-BLOCK.md) qualifies RW/RO/negative completions |

No missing necessary device driver was demonstrated. Firmware framebuffer
profiles remain fixed-size. GPU output changes use virtio DISPLAY events and
fenced GET_DISPLAY_INFO; VNC ExtendedDesktopSize supplies the host preference.
The guest does not implement a window-system protocol or an extra process.
Only the configured primary scanout is qualified; multihead and device hotplug
remain outside this gate. The later initial-preference batch below also
qualifies actual disabled/same-size reconnected output.

## Implemented recovery

A disabled GPU output preserves the last logical geometry. Reconnection now
reports `Display::Some` even at identical dimensions, requires full repaint
and SET_SCANOUT, and preserves the resource retirement ledger. The new driver
regression fails before this fix and passes afterward. Existing fenced detach,
failed-command quarantine and retained-reader tests remain green; a display
event never authorizes releasing DMA backing.

The actual shell separately suspends unsupported 1024x64 output, drains physical
reports, completes held-button/modifier releases and returns to 1024x768 with
fresh pixels and working unmodified input. This is same-size logical recovery,
not proof of hardware disconnect/reconnect.

## Verification and reproduction

All executable controls ran on mind, using its private nightly-2026-10-26
toolchain. The display/virtio suites pass 89 tests, including 22 GPU tests.
Four runner controls and five image/layout controls pass; the latter reject
mutated/missing/extra/symlink inputs, wrong contract/TLS, an unaccepted loader
closure and missing/shifted responsive page edges.

The build-only Spark2 tree is
`/home/crab/Projects/AluminOS-platform-cross-20261031-d4420fc8`; invocation
`target/xtask/logs/run-1793477452588743248-1985005` retains the exact source
snapshot, candidate, compiler/database/assets, commands and provenance. It used
two build jobs and executed no x86 test or guest. It includes integrated
`a7596415` sources and the unchanged baseline shell assets. Later app-only
integration was not substituted into this frozen image.

The execution tree is mind:
`/home/crab/Projects/AluminOS-platform-20261031-d4420fc8`.
From that tree:

```sh
python3 -B tests/x86-platform/test_kvm_modes.py
python3 -B scripts/test-shell-modes.py target/platform-image01 \
  artifacts/platform/NEW-RUN --target x86_64 \
  --mind-kvm-bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle
```

The packaged image manifest SHA256 is
`98fecd116210ee0ea812b2a4b9cf2a08259ac21e6e3501939839a4246f323bb5`.
The full accepted loader/library/firmware/ROM bundle is pinned by manifest
`2a5db285a31d70b6b43a8e9c47dce6c0eb4980d2a94c35379c355d64c53b4cdd`.
The replay checks all image/bundle bytes, copies pristine VARS, refreshes only
the copied boot-time scalar, uses the previously qualified host CPU/clock
options and requires actual `query-kvm` enabled/present. Certificates must
remain valid; later reproduction needs a new build/package with fresh inputs.

Final raw output: `artifacts/platform/kvm-modes05/`, result SHA256
`251b1d61a0a745eb6fff0ec9b42c0dbe477e5f816bc3cb05d86e0b2b7c732f0e`.
All four modes (800x600, 1280x720, 640x480, 1024x768) pass real scanout/retained
proofs, responsive browser width/height and shell/secondary public Page extents.
The primary legacy PageClient has no viewport log: its independent CSS markers
prove actual page geometry. Physical focus, title movement, corner resize,
suspension/recovery, secondary retirement and acknowledged QMP quit/exit0 pass.
Actual 640x480, recovery and post-close rasters were inspected.

Earlier runs remain intact: 01 rejected a missing transfer before VM launch;
02 passed the earlier gate; 03 rejected the invalid assumption that the primary
emits a UI-only viewport log; 04 passed corrected primary geometry; 05 retains
the final executable helpers. Driver red/green and runner/control logs remain
under `artifacts/platform/`. No failed run or generated dump is committed.

## Arbitrary-width follow-up

`kvm-modes06-unaligned` reproduces the pinned QEMU PPM exporter defect at
1025x769: declared packed RGB length2364675, actual2365444, exactly one zero
byte after every row. The failure is retained. The mind-only capture adapter
now accepts this exact four-byte row envelope with zero padding; malformed
lengths and nonzero padding still fail. Ordinary PPM parsing outside the
authenticated mind replay is unchanged.

`kvm-modes07-unaligned` passes the complete gate with the additional1025x769
mode. Six executable controls pass (`kvm-image-controls04.log`). Seven paired
PPM/PNG captures were taken while QMP paused the same guest. Independent
ImageMagick decoding proves every normalized RGB byte equals its PNG peer;
`independent-png-proof.json` retains the tool hash/closure and all pair hashes.
The odd-width PNG was visually inspected. Guest input/focus and responsive
Page/body geometry pass at that width; later suspension/recovery/close still
pass. Paused diagnostic captures are not performance measurements.

Result SHA256:
`980b44a72de8687449b8b5c87cca1d89f209b8f375f53822f2f68d81db285884`;
independent PNG proof SHA256:
`ca800dec4104bbbb3acb30d803a12050456b31686a03af33c83b8be2e2b00741`.
Reproduction uses the same command above with a fresh output name; the current
mind gate includes1025x769. Raw files remain in
`artifacts/platform/kvm-modes07-unaligned/`, with the independent replay command
in `artifacts/platform/verify-paired-png.py`.

## Initial preference and real reconnection

The old image's `kvm-initial08-red` fails: QEMU starts with preferred1920x1080
but the shell/scanout stays1024x768 before any VNC request. A new executable
driver regression reproduces the missing initial query without DISPLAY. The
driver now discovers that preference once through the typed mode API; later
no-event polls remain command-free. Initially disabled output preserves boot
geometry and subsequently reconnects. The full package check passes90 tests;
the final focused GPU check adds initially-disabled coverage and passes24 tests
(`initial-preference-{red,green}.log`, `initial-disabled-green.log`).

Build-only invocation `run-1793478123833726835-2124377` retains the changed
driver and all authenticated inputs in the same isolated Spark2 tree. Image
`target/platform-image02-initial` manifest SHA256:
`96beaa1a02e90315c8e9e142fc34fde1b57cd19da046ec1eb76616825a865363`.
Replay with `--initial-preference 1920 1080` and this image.

Mind `artifacts/platform/kvm-initial09-green` passes initial1920x1080 before
any VNC connection, the complete five-mode gate, actual zero-extent disable
then same-size1024x768 reconnect, gestures, unsupported-mode recovery, input,
secondary retirement and clean QMP quit. QEMU's VNC UI-info hook forwards0x0
to virtio GPU, which clears the enabled-output bit. A fresh same-size typed
mode/full retained-pixel proof after reconnect establishes that the driver
observed disable; an unchanged enabled event would produce no mode. Request
offsets are in `mode-requests.jsonl` and `result.json`; final result SHA256:
`0be63149b5f08933e57763bd56ccb4c8b8132947dcf2ccc16669b1db6b8c4134`.
Initial-size and reconnected rasters were visually inspected. The prior source
and failed actual run remain intact.

Stable-baseline real app views now have [a separate geometry gate](KVM-APP-GEOMETRY.md).
Latest integrated UI and multimedia across mode changes remain separate
combined-consumer scopes. No performance or Linux comparison is claimed.

## Stable diagnostic starting geometry

Initial preference discovery exposes QEMU's default1280x800, while xtask's
existing static panel/input/browser fixtures assume1024x768. The diagnostic
GPU device arguments now pin `xres=1024,yres=768`; closed validation rejects
missing or changed preferences. Custom KVM/frontend preferences remain
configurable, as the1920x1080 gate above demonstrates. No kernel or product
default policy was changed.

The new argument regression first fails, then82 xtask library/display/launch/
network checks pass (four pre-existing ignores). Separate related-profile
checks are in `artifacts/platform/gpu-fixture-related-profiles.log`.
Build-only invocation `run-1793478862712025193-2274140` binds the native GPU
kernel and exact GPU argument extracted from its frozen xtask source.
Mind `artifacts/platform/kvm-gpu-fixture01` verifies every initial1024x768
panel pixel, then every pixel after four real VNC mode switches, followed by
acknowledged quit/exit0 and owned process removal. The initial raster was
visually inspected. Result SHA256:
`7bdb6ecb6b62c61fe4f3210bce667dd97099632f20a2c225ffbf179e0325fe1b`.
The exact focused replay is retained as
`artifacts/platform/kvm-gpu-fixture01/executed-runner.py`; it uses the existing
`test-gpu-mode.py` protocol and `test-display.py` oracle, with authenticated
mind runtime inputs and the separately pinned original OVMF. No guest/test
executed on the Spark build host.

The workspace replay also accepts a packaged build-only image through
`--target x86_64 --mind-kvm-bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle`.
It reuses `kvm_modes.prepare` for image/loader/CPU authentication and fresh copied
boot time; ARM freshness and build13-only diagnostic guards remain unchanged.
`tests/shell-workspace/test_launch.py` covers closed architecture dispatch and
ARM clock rejection. Mind `artifacts/platform/workspace-controls03.log` retains
host controls. Initial current-selector replay `x86-workspace-selector01`
reaches the physical desktop but times out because ARM's Server button coordinate
misses the narrower x86 text layout; its scanout and diagnostics are preserved.
This is launch acceptance, not selector or workspace completion.
