# Display mode changes in the browser owner

Status: accepted after scoped parent source and ARM guest evidence review.

The native browser owner consumes Display::poll_mode_change before device input.
A changed mode allocates a new output Frame, reflows the retained desktop, retires
old direct-scanout readers, clears stale preedit and pointer coordinates, and
invalidates the full output. Window/view identities and retained application
images survive. Windows shrink to fit; growing output does not maximize them.
The owner queues ordinary browser viewport resize outside every service borrow.
Old pointer/wheel/resize commands are discarded because their coordinates belong
to the former output; delivered held buttons are released before negotiating the
new viewport. Keyboard state survives. Subsequent absolute input uses the new
inclusive output endpoints. Unchanged modes allocate and damage nothing.

Output height below the existing 36-pixel title is rejected. Current validated
VNC modes are all larger. Supporting smaller outputs requires alternate shell
layout rather than underflowing native body extents. On allocation, hardware or
scene failure the existing owner failure path terminates explicitly.

Verification is ARM only on spark-2, nightly-2026-10-26, max eight jobs. New
Desktop output/pixel tests first failed on missing resize_output, then passed.
Browser input tests cover terminating held pointer state on mode change.
`scripts/test-browser-mode.py` replays a frozen actual browser-gpu KVM launch,
requests four VNC modes and checks owner markers, actual browser backing-store
geometry, scanout dimensions, nonuniform rendered page pixels and newly exposed
desktop margin pixels. It is not an exact Google-page snapshot test, and does not
prove shell UI or arbitrary interactive workloads.

Dedicated runner: ~/Projects/AluminOS-shell-ec5c1a1b on spark-2. Green immutable
source/boot: target/xtask/logs/run-1793396973526539783-2851576 and its
`aarch64-browser-gpu-1793397010703284864-2851576` guest. Replay output:
artifacts/shell/browser-mode-replay01 (all four passed; capture inspected).
Negative baseline restores HEAD browser_owner without the new mode poll in an
isolated ignored source tree. The same executable regression fails waiting for
800x600/800x564, preserved in artifacts/shell/browser-mode-red-replay.
The diagnostic original xtask run remains unverified by design; only the focused
replay is a passing gate. All failed builds/replays remain archived.

The explicit unchanged candidate descriptor is osrasterinterface01 at
`d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c`.
The runner admission change does not relax any archive/resource/evidence pin.

Parent inspected source/boot hashes, all four output markers/capture sizes and
the actual1280x720 Google render. This proves output/viewport adaptation within
the replay scope, not shell embedding or arbitrary-page interaction. Coordinator
review artifacts: `target/parallel-arm-integration/browser-mode-review/`.
