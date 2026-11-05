# Native derp desktop binding

This is additive UI-only code. `Bindings.cpp` uses shell NativeFunctions;
`RustHost.cpp` converts those calls to the actual Rust exports in `runtime.rs`.
No engine archive is changed. The image supplies the persistent Windows/Desktop/
shared Registry through NativeServices and exports an image-owned Runtime via
`export_derp!`. The backend queues owned open/close tasks, never polls HTTP or
calls JS under native borrows. JS close success only queues the stop; the native
owner task stops/drains the producer before completing registry removal.

ARM verification on spark-3, from this checkout's dedicated deployment:

```sh
cargo +nightly-2026-10-26 test --manifest-path personality/derp-desktop/Cargo.toml --target-dir target/derp-boundary -j4
python3 personality/derp-desktop/compile.py artifacts/cxx artifacts/derp/binder-build --shell-header personality/browser-shell/Bindings.h --embedding-headers personality/browser-shell
```

The copied cache comes from Spark2's read-only `AluminOS-closure15-normal01/work`.
Only headers/generated includes/sysroot includes and compiler shared libraries
were copied. Original compile_commands and compiler SHA are checked; the source
cache remains read-only. Per-object commands and provenance stay under ignored
output. Installer and factory headers come from this checkout's reviewed shell
embedding. The kernel build compiles all four app objects beside the four shell
objects, with separate output paths.

Actual Rust export tests cover wrong-owner/reentry, bad UTF-8 and buffers,
ready-handshake admission, owned clipboard values, stale/wrong-view tokens,
queued stop, early completion rejection, veto and retired views. Owner-check
and synchronous-close mutations fail on ARM; corrected tests pass. C++ compile
passes with the exact ARM closure flags. These contract tests alone do not prove
in-guest behavior.

The concrete image backend now initializes at shell startup and uses the single
composition's Registry. A physically launched native app view3 delivers ready/
onOpen and renders the real library; parent frozen-source and independent
scanout replay are historical records retained in Git at
`54ddbc59:docs/08-parallel-arm-integration.md`. This qualifies
launch/root delivery/render, while dynamic window chrome and further usage remain
open. openResolved obtains typed metadata through ordinary app HTTP, with the
buffered Fetch framing adapter now covered by ARM red/green tests.

Physical selection/Enter now also resolves the text target through a real POST,
creates independent view4 and renders arm-notes.txt. Parent frozen-source,
image/clock and retained/QMP pixel checks are recorded in that historical plan;
they do not qualify the current Ladybird migration.
This is text opening, not close or edit/save acceptance.

Still required: other associations, close veto/renderer drain/reopen,
cross-window clipboard operations, paste/import/export/picker services,
and combined app media/video/focus qualification. Unsupported methods reject
explicitly rather than reporting success.
