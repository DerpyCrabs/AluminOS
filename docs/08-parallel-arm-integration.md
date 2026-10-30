# Parallel ARM desktop integration

Current user scope: 2026-10-31. This plan records acceptance and coordination,
not implementation success. Earlier x86-only and Spark restrictions are
superseded for this work. Preserve x86 source; run only ARM verification.

## Work ownership

| Track | Runner | Local branch | Remote source directory | Ownership |
|---|---|---|---|---|
| Desktop | spark-2 | `t3/ladybird-desktop-shell` | `~/Projects/AluminOS-shell-ec5c1a1b` | `ui/`, shell embedding, browser guest wiring |
| Apps | spark-3 | `t3/derp-media-app-integration` | `~/Projects/AluminOS-derp-7715dbfc` | derp integration and additive browser service bindings |
| Platform | spark-1 | `t3/spark1-virtio-display` | Worker-selected isolated directory | drivers, board, lower runtime and platform tests |

The parent owns integration and scope documentation. Coordinate shared files
before edits. Each worker commits in its isolated local worktree and deploys
only to its dedicated remote source tree. Do not use the unmodified remote
wrapper for these tracks: it routes every ARM run to spark-3.

Spark-1 runs personal services. Provisioning must preserve them; start with two
build jobs and a guest of at most 2 GiB given the observed available memory.
Spark-2/3 builds use at most eight jobs. Use nightly-2026-10-26 and explicit
`--target aarch64` guest cases.

## Integration contracts

The desktop owns window and browser-view identity, lifecycle, focus and retained
content composition. Apps consume that public API rather than creating a second
window registry. The platform exposes typed display-mode changes; the desktop
consumes them without depending on virtio registers or QEMU protocols.

Retain the existing Image/SurfacePool ownership model. Presentation must distinguish
CPU readers, device DMA and host-resource completion before reuse. Mode changes
must safely retire old backing and update shell geometry and input coordinates.

The current browser entry has singleton NativeView and interaction state. Do not
initialize the engine twice or assume a registry alone proves multiple browser
windows. The UI embedding must coexist with unchanged browser engine semantics;
actual simultaneous rendering and input are acceptance requirements.

The parent reviews each completed diff and its regression/guest evidence before
integrating. After every integration commit, notify remaining workers with the
commit SHA; they rebase and repeat affected checks. Keep raw results, including
failures, under ignored `target/` or `artifacts/`. Documentation holds concise
results and reproduction commands, not run dumps.

## Full-request acceptance

All rows remain open until linked implementation and matching evidence exist.
Compilation, host mocks, a window registry or a static web page alone do not
prove guest acceptance.

| Requirement | Required evidence | State |
|---|---|---|
| Three parallel Spark workflows | Separate source trees, goals, runner allocations and actual ARM build/test runs on each host | In progress |
| Bugs and glaring omissions | Concrete defects, failing regressions before fixes, passing regressions and relevant ARM guest checks after fixes | Open |
| Ladybird desktop UI | EffectWeb/Effect source and built assets; live Ladybird-rendered panel/decorations; launcher, move, resize, focus and browser chrome exercised in ARM guest | Open |
| Browser composition | Shell and browser views render together with distinct identities, correct input routing, retained content and explicit completion/reuse tests | Open |
| derp applications | Original reference project untouched; actual copied/integrated apps launch in Ladybird windows; meaningful Linux-client integration operations verified in ARM guest | Open |
| QEMU devices and resolution | Inventory-based gap assessment; needed drivers with specification coverage; mode changes exercised with rendering and input updates; executable regressions | Open |
| Performance | Reproducible matched before/after measurements of changed paths, retained raw data and failures; matched Linux guest comparison for any Linux-relative claim | Open |
| Architecture | Diff review and executable policy checks showing one process/address space/privilege level, direct typed native services, no guest Linux/Wayland/portals/security boundary | Open |
| Combined acceptance | Integrated revision boots on ARM and exercises shell, browser, derp app lifecycle and display-mode changes together; rendered result inspected | Open |

`~/Projects/EffectWeb` and `~/Projects/derp-media-server` exist on the coordinator.
`~/Projects/derp-workspace` was absent at initial inspection; search known
locations before declaring that reference unavailable. Never edit reference
projects as a side effect of integration.

## Coordinator regression: fresh-checkout QMP tests

The QMP library tests included an ignored historical benchmark log at compile
time. A source-only ARM checkout on spark-2 reproduced the missing-file compile
failure. The test now consumes a three-message synthetic protocol fixture in
`xtask/tests/fixtures/`, retaining the reset/quit lifecycle assertions without
requiring or claiming a benchmark replay.

On spark-2, nightly-2026-10-26, one build job:
`cargo test -p xtask --lib qmp::tests` passes six tests; the existing real-QEMU
smoke remains ignored. The isolated source tree is
`~/Projects/AluminOS-parent-qmp-fixture`. Red/green output is retained on the
coordinator under `target/parallel-arm-integration/qmp-fixture/`. This result
proves test reproducibility and protocol regressions only, not guest UI behavior.
