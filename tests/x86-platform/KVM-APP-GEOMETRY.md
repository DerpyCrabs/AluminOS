# Real app geometry on the stable x86/KVM baseline

The native Library, ordinary primary browser and shell pass five real output
modes: 800x600, 1025x769, 1280x720, 640x480 and 1024x768. Each mode requires the actual
app Page viewport, measured native content bounds and retained body/overlay
fingerprints matching QMP pixels. Physical panel clicks then require completed
focus delivery and correctly rendered primary/app content. The native app
retires through its title close control; primary content continues and owned
QEMU/backend/gateway cleanup completes.

Readiness is stronger than a toolbar or Loading frame: one exact launched
view ID, native ready, 15 successful real asset modules, a fresh root directory
HTTP 200 and populated FileImage glyph rows are required before app input.
Inspected 640x480 and 1025x769 captures show CopyTarget, MoveTarget, Source,
arm-colors.png, arm-notes.txt and arm-tone.wav. The original app frontend/backend
bytes are copied unchanged; no substitute app HTML is injected. Primary
`/shell-input` uses the existing controlled page; the reviewed gateway keeps
`/desktop`, API and assets on the real external proxy.

This is the frozen stable `native-capacity-x86-02`/baseline-shell image, not
latest theme/server-choice/native-host/media acceptance. Image
`target/platform-image02-initial` retains manifest SHA256 96beaa1a… and the
earlier reviewed initial-preference driver. Current UI/selection work is not
silently substituted into that image. No new driver or application behavior
was needed.

All execution is on mind in
`/home/crab/Projects/AluminOS-platform-20261031-d4420fc8`.
The source/backend reference is untouched. The existing authenticated copied
backend SHA256 20eee4f8… and normal frontend create a fresh owned fixture on
port 32500; the owned TLS gateway uses 8443 and private display sockets. Fixture
command, configuration, roots, data, asset hashes/file set and symlinks are checked.
Two control groups plus 3 layout and 11 mode-oracle controls pass remotely.

Reproduce with fresh fixture/output names using `flow.py prepare-backend` as
documented in [the shared runner](../desktop-ux/README.md), then:

```sh
python3 -B tests/x86-platform/test_app_modes.py
python3 -B tests/x86-platform/app_modes.py target/platform-image02-initial \
  target/NEW-APP-FIXTURE /home/crab/Projects/AluminOS-mind/target/qemu-bundle \
  artifacts/platform/NEW-APP-MODES
```

Final data: `artifacts/platform/kvm-app-modes03/`; result SHA256
`5c3329a0dd3681b626eea019b3147e9cf0b1928ced42d10463a95fe532f2bc7b`.
The executed helper SHA256 34278329… equals committed source. Exact helpers,
transitive imports, gateway, fixture/image/bundle manifests, HTTP/QMP/serial and
captures remain in that archive. Fresh data is `target/app-mode-fixture03/`.
Runs 01/02 remain intact; later runs strengthen fixture admission and preserve
all verifier dependencies. No executable test or guest ran locally or on an
ARM machine. Text editing/saving,clipboard,media and latest integrated UI
stability are outside this geometry claim.
