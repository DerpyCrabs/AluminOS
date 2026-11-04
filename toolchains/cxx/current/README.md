# Current Ladybird migration

`source.lock` pins upstream `51ef0d743ceca25863847f8cea208c1c6f7031ce`,
selected at the start of the November 2026 upgrade. `dependencies.lock` pins
source archives, including ICU 78.3. This is distinct from the January 2026
browser baseline still used by the existing browser packaging recipes.

The current C++/Rust JS engine executes in an x86 AluminOS guest: native timers,
JavaScript array operations, ICU formatting and resizable ArrayBuffer
preservation/zeroing and a drained/joined GC worker are exercised by `fixtures/engine.cpp`. Its native event
loop is a single-owner qualification embedding, not the browser frontend.
The current Ladybird browser frontend, performance at 720p120 and hardware video
decode remain unfinished; a successful engine probe establishes none of these.

Build on Spark 2 with the isolated SDK (native mlibc/libc++, host tools and
ICU 78.3); do not replace the accepted browser SDK. Paths below are runner-local:

```sh
python3 toolchains/cxx/current/prepare.py --work target/ladybird-upgrade/prepared-current
python3 toolchains/cxx/current/build-engine.py \
  --sources target/ladybird-upgrade/prepared-current \
  --sdk target/ladybird-upgrade/current-sdk \
  --work target/ladybird-upgrade/build-engine \
  --rust-work target/ladybird-upgrade/rust-recipe --jobs 4
python3 toolchains/cxx/current/package-engine.py \
  --build target/ladybird-upgrade/build-engine \
  --sdk target/ladybird-upgrade/current-sdk \
  --entry /home/crab/Projects/AluminOS-cxx-entry \
  --bridge /home/crab/Projects/AluminOS-libc-runtime-0058/evidence/allocator-bridge.o \
  --output target/ladybird-upgrade/package-UNIQUE
```

The packager prints `absolute-manifest-path@sha256`. Pass that literal result
through `ALUMINOS_CURRENT_ENGINE` to the normal runner:

```sh
ALUMINOS_CURRENT_ENGINE='MANIFEST@SHA256' scripts/remote.sh run \
  --runner spark-2 --target x86_64 --case cxx --timeout 45
```

The freezer verifies the selected manifest and every archive before copying;
legacy bundles retain their existing pins and fixed schema. Rust uses native
local-exec TLS and a separately built native standard library. VA cages reserve
addresses only; committed pages and partial decommit use the OS owned mapping
and retirement interfaces. No host process, Linux syscall layer or fake JS
result is used. Guest success must be corroborated by the runner's final
`outcome.json` and validators.

Build receipts, compiler logs, failed runs and packaged manifests are retained
under the ignored `target/ladybird-upgrade/` on Spark 2; VM reports are under
`target/remote-evidence/spark-2/`. `test_freeze.py` tests tamper rejection;
`test_generated.py` checks parallel build inputs against in-flight readers.

Verified current-engine run: `target/remote-evidence/spark-2/run.4gmNKvvA/`
(invocation `run-1793827591314489568-2002289`). The final host outcome passed.
Legacy C++ runtime regression also passed: `run.qw9pwPYS`.

For the graphics/URL qualification, first build `libpsl` with `build-psl.py`
(`--source prepared-current/libpsl --sdk current-sdk --work build-psl`, using
the full upgrade paths), then pass `--graphics` to `build-engine.py` in a
separate build directory. The native runtime archive resolves the upstream
Rust crates in one Cargo feature graph, avoiding duplicate C ABI definitions
from independently built static libraries. Packaging uses this single archive.
libpsl's MIT notice and the public-suffix data source/license are installed in
the isolated SDK's `usr/share/licenses/libpsl/`.

Graphics qualification passed with final host validation in
`target/remote-evidence/spark-2/run.n6DS0yXg/` (invocation
`run-1793828697631296019-2210841`): IDNA URL normalization, registrable domain
lookup, PNG encoding with independent libpng pixel comparison, and the JS/GC
lifecycle checks above. This is a library qualification, not the browser UI.

`--graphics --web` builds the current LibWeb, LibWebCommon, LibCompositing and
their generated C++/Rust bindings. Use a separate `build-web` directory and the
default `AluminOSCurrentJSProbe` target to include native Wasm qualification.
The bindings Cargo build waits for the genuine WebIDL generator; dependency
headers are published from Cargo's successful build-script receipts. Native
packaging keeps Rust in one archive rather than merging duplicate Rust objects
into each C++ library. `data.lock` pins HSTS data and GL extension headers with
their licenses. Khronos headers are pinned in `dependencies.lock`.

On AluminOS, Wasm validation selects upstream's explicitly bounds-checked
scalar and SIMD instructions. Memory uses native reserve/commit/release. Wasm
JIT remains disabled until executable-memory and fault-redirection contracts
are implemented; no Unix signal handler is emulated.

Full library build: Spark's `target/ladybird-upgrade/build-web/1793830126083223089.json`.
Native runtime qualification: `target/remote-evidence/spark-2/run.RQjjTTui/`,
invocation `run-1793830173816659058-2510932`, with successful final host outcome.
It covers JS/GC, URL/PNG and actual scalar/SIMD Wasm execution, boundary traps,
and continued execution after a trap. It does **not** exercise a LibWeb page,
the new compositor integration, display FPS or hardware video decoding.
Four helper tests passed on Spark; retained output:
`target/ladybird-upgrade/helper-tests.log`.

`--graphics --web --page` additionally exercises a real Page/LocalTraversable,
HTML parsing through DOMParser, DOM mutation/selectors, CSS declarations and
event dispatch. Its font provider loads pinned upstream SerenitySans bytes;
the font and its license remain in the prepared upstream source archive.
Native anonymous buffers own fixed, zero-initialized extents and make independent
bounded snapshots. Web shutdown finalizes documents while their agent/event loop
is alive, then destroys the VM and joins the GC worker.

This qualification passed final host validation in
`target/remote-evidence/spark-2/run.ClE9dyCG/` (invocation
`run-1793831724749523235-2808780`). It also runs the JS/graphics/Wasm checks above.
It does not yet prove page layout, browser UI, GPU rendering, FPS or video decode.
The overlapping-patch regression passed on Spark; output is retained at
`target/ladybird-upgrade/patch-tree-tests-current.log` on the desktop.

The page probe now also checks exact layout geometry and records a display list.
Render/Paint workers retain their upstream 64 MiB stacks. Native shutdown drains
owned cleanup jobs, including jobs handed between stages, then joins the workers.
The x86 CXX profile therefore has an explicit 1 GiB launch contract and a matching
1024-table bootstrap/validation budget; other profiles keep their existing limits.

Run `run.ZlWw5LiW` returned CXX entry 0 after recording 344 bytes and completing
shutdown. Its original host outcome remains failed because the memory validator
still used the old 512-table limit. Revalidation of the preserved serial succeeded
on Spark in `target/ladybird-upgrade/page13-revalidation/`; the local transcript is
`target/ladybird-upgrade/page13-revalidation.log`. All 23 launch tests and both
memory-validator tests passed. This still does not establish rendered pixels.

`build-skia.py --sources ... --sdk ... --baseline-sdk ... --work ...` builds the
Skia 148 revision pinned by this Ladybird's upstream port. It reuses the reviewed
native ABI/compiler profile with the new SDK, preserves the source license, and
checks x86 archive members and the actual Ganesh Vulkan implementation. Spark's
`target/ladybird-upgrade/build-skia/1793832752287034824.json` records a successful
build. The native GPU qualification below additionally executes this archive.
Full browser frontend migration remains pending.

Passing `--skia-build target/ladybird-upgrade/build-skia` to `build-engine.py`
with `--graphics --web --page` additionally builds the current compositor's
actual display-list player. The native fixture rasterizes the HTML document,
checks its background and text pixels, and emits a PNG for visual inspection.
Full host validation passed in `target/remote-evidence/spark-2/run.KMMKjEkq/`
(invocation `run-1793833035487816098-3061848`). The retained PNG is
`target/ladybird-upgrade/current-page.png` locally and `current-page.png` beside
that invocation's remote serial log. Its rendered text and rectangle were
inspected. This is CPU raster qualification with Skia 148, not GPU execution.


`--gpu-page` with the same engine build options moves the page pixel oracle
inside the native Vulkan scene lifetime. Package the resulting closure, then use
`ALUMINOS_CURRENT_ENGINE=<manifest>@<sha256> ALUMINOS_MESA_BUILD=1
ALUMINOS_SKIA_BUILD=1 scripts/remote.sh build --target x86_64 --case mesa-nvidia`.
Run its authenticated FAT on Mind with `ALUMINOS_SKIA_BUILD=1` and the normal
`mesa-nvidia` runner. A CPU-only invocation of this package fails explicitly.

Both complete host cycles passed in `target/remote-evidence/mind/run.KMeTJdL8/`
(invocation `run-1793834922376273364-146921`). This covers actual current LibWeb
HTML/layout/display-list generation, Skia 148 GPU text/background pixels,
asynchronous GPU image publication, bounded surface reuse/resize, retained
composition with zero CPU pixel uploads, and full VM/GPU teardown. The GPU pixel
oracle produced 352 foreground text pixels. `target/ladybird-upgrade/current-gpu-page.png`
was inspected; Mind retains the same PNG under its build tree's corresponding
`target/ladybird-upgrade/` directory. Readback is confined to the qualification.
This does not establish full browser interactions, 120 FPS or video decoding.

Terminal VM shutdown cancels owner-thread deferred callbacks before exhaustive
GC, then joins stage workers and discards final cleanup callbacks. Deferred
platform callbacks retain GC roots and cannot outlive that VM. The finite probe
verifies capture reclamation and a working subsequent event loop. The native
GPU backend is task-confined; image publication submits without a CPU wait and
retains the surface until consumer retirement.
