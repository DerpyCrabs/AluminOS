# Native derp desktop binding (integration pending)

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
python3 personality/derp-desktop/compile.py artifacts/cxx artifacts/derp/binder-build --shell-header artifacts/cxx/compile-src/personality/browser-shell/Bindings.h
```

The copied cache comes from Spark2's read-only `AluminOS-closure15-normal01/work`.
Only headers/generated includes/sysroot includes and compiler shared libraries
were copied. Original compile_commands and compiler SHA are checked; no compile
runs on Spark2. Per-object commands and provenance stay under ignored output.
The installer header is an explicit source input from the shell track until its
reviewed commit lands; it is never silently substituted.

Actual Rust export tests cover wrong-owner/reentry, bad UTF-8 and buffers,
ready-handshake admission, owned clipboard values, stale/wrong-view tokens,
queued stop, early completion rejection, veto and retired views. Owner-check
and synchronous-close mutations fail on ARM; corrected tests pass. C++ compile
passes with the exact ARM closure flags. This does not establish in-guest binding.

Still required: concrete image backend/embedding startup and guest interaction;
async host metadata resolution for open(path); file paste/import/export/picker
services; media decode/output and focus. Unsupported methods reject explicitly.
