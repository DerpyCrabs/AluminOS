# Native C/C++ toolchain and sysroot entry

Normal x86 native/browser input freezing now derives libc and its allocator
bridge with the existing capacity-aware frg reactivation fix from
`arm-browser/derivative13/recipe/reactivation.patch`. A 32768-byte bucket has
only seven objects, so the former fixed threshold of eight prevented reuse.
`frg_reactivation.py` discovers actual header consumers through compiler
dependencies, reproduces each original object's non-debug bytes before
rebuilding it, and preserves all other archive members. The SDK stays immutable.
The owner/remote/mixed regression cases run against both original and corrected
headers. Build commands are unchanged; generated objects, controls, dependencies
and hash manifests live under ignored `target/cxx-frg-reactivation/` on the runner.
The qualified x86 closure rebuilt 50 libc consumers and the allocator bridge.

**Current milestone:** 22 genuine upstream Ladybird archives, including LibJS,
LibUnicode, LibGfx, LibHTTP, LibMedia and full LibCore, compile for both native targets. CPU Skia/fonts,
SDL and 15 LibWeb syntax/canvas/binding objects also compile. WebGL is explicitly
unavailable. Gfx/HTTP/Media strict links retain 108 personality imports plus
11/2/6 legacy IPC symbols; no other unresolved helpers remain.
See [browser build commands and limits](BROWSER.md), [ADR 0020](../../adr/0020-browser-engine-closure.md)
and [the frozen personality ABI](../../personality/libc/RUNTIME-ABI.md).
Full LibWeb configuration stops at typed worker endpoint generation; no executable runtime or browser is claimed.

The rest of this page records the earlier **ADR 0013 first-compile baseline**.
Its `entry.sh probe` and failing logs are retained as historical evidence; use
the new recipe for the archive milestone, not the old `entry.sh archives` gate.
Do not run `bootstrap` over a source tree containing edits.

This was an executable first-compile recipe, **not a working Ladybird port**.
It builds a freestanding ABI object and attempts unchanged upstream AK and
LibCoreMinimal translation units for both architectures. It returns nonzero
when either compile or mlibc configuration fails. It never fabricates libc
headers, archives, generators or successful unresolved links.

## Run on Spark 2 or 3

From the checkout, copy only this directory (no local build):

```sh
rsync -a toolchains/cxx/ spark-2:Projects/AluminOS-cxx-entry/entry/
ssh spark-2 '~/Projects/AluminOS-cxx-entry/entry/entry.sh bootstrap'
ssh spark-2 '~/Projects/AluminOS-cxx-entry/entry/entry.sh probe all'
```

Substitute `spark-3` to use the other allowed runner. The script checks actual
runner hostnames. `CXX_WORK` selects an isolated absolute working directory;
`CXX_JOBS` is 1–8 (default 8). Bootstrap downloads about 125 MiB, with a
100 MB per-file limit and 180-second per-file deadline, checks every SHA256,
and extracts only into `$CXX_WORK/{host,source}`. No sudo, apt install, full
LLVM build, vcpkg dependency closure or QEMU. It requires the runner's existing
Python 3/pip, curl, tar, dpkg-deb and coreutils. Host shared libraries are used
only to run the compiler/build tools on Ubuntu, never installed in sysroots.
Bootstrap refreshes pinned sources: make port patches separately before using
it on a directory containing source edits.

`probe` creates empty native `sysroots/{aarch64,x86_64}/usr/{include,lib}` if
absent. These directories are deliberately **incomplete**, not usable sysroots.
The toolchain permits only compiler resource headers and those native header
roots; there is no fallback to `/usr/include`, host libstdc++ or Linux libc.
It independently compiles `AK/Base64.cpp` and
`Libraries/LibCore/AddressInfoVector.cpp` using C++23 and `-fno-exceptions`.
These are object targets named `AK-entry`/`LibCoreMinimal-entry`, not the complete
upstream archives. Separately it runs real mlibc headers-only configuration with
Meson `system='aluminos'` and downloads disabled.

The recorded Spark 2 run on 2026-10-26 returned **1**:

- Both ELF ABI objects compile, with no Linux predefined macro; headers report
  EM_AARCH64 / EM_X86_64, ELF64, little-endian, relocatable.
- Both upstream translation units, on both targets, fail at
  `AK/Platform.h:270:18: fatal error: 'unistd.h' file not found`.
- Both mlibc configurations fail at `meson.build:330:1`:
  `No sysdeps defined for OS: aluminos`.
- ARM disassembly reads `TPIDR_EL1`; x86 uses FS and allocates stack space
  rather than a red zone. These objects were not linked or executed.

Raw command lines, diagnostics, exit statuses and disassembly are in
[evidence](evidence/). The probe output is expected to change as the **real**
sysroot is implemented; do not make expected failures count as success.

## After the personality is implemented

See [ADR 0013](../../adr/0013-cxx-toolchain.md) for concrete prerequisites.
The separate `archives` action invokes upstream `Meta/Lagom` and its actual
`AK` / `LibCoreMinimal` targets. It has not reached configuration successfully
in this entry task. Supply real static libc, libc++, libc++abi and compiler-rt,
installed target simdutf 7.4.0 and FastFloat 8.1.0, a working pthread ABI, and
AluminOS Ladybird platform patches first. Generated libc++ `__config_site`
must come from its target configuration, not from a Linux package.

Host generators follow the closest upstream working example,
`Meta/Lagom/BuildFuzzers.sh` (host tools installation followed by import in a
cross build). With host dependencies prepared independently:

```sh
# On the runner, using bootstrap's private LLVM/CMake/Ninja PATH and library path.
cmake -S "$LADYBIRD/Meta/Lagom" -B "$CXX_WORK/build/host-tools" -G Ninja \
  -DCMAKE_C_COMPILER="$CXX_WORK/host/usr/lib/llvm-19/bin/clang" \
  -DCMAKE_CXX_COMPILER="$CXX_WORK/host/usr/lib/llvm-19/bin/clang++" \
  -DCMAKE_PREFIX_PATH="$HOST_DEPS" -DCMAKE_BUILD_TYPE=Release \
  -DLAGOM_TOOLS_ONLY=ON -DINSTALL_LAGOM_TOOLS=ON -Dpackage=LagomTools \
  -DBUILD_SHARED_LIBS=OFF -DENABLE_SWIFT=OFF -DENABLE_LTO_FOR_RELEASE=OFF \
  -DBUILD_TESTING=OFF -DCMAKE_CXX_SCAN_FOR_MODULES=OFF \
  -DCMAKE_INSTALL_PREFIX="$CXX_WORK/host-tools-install"
cmake --build "$CXX_WORK/build/host-tools" --target install --parallel 8
LAGOM_TOOLS_DIR="$CXX_WORK/host-tools-install/share/LagomTools" \
  ./entry.sh archives all
```

These later commands are a continuation recipe, **not executed evidence**.
Host tools may use Linux headers/libraries. They must not be copied into target
sysroots. The toolchain uses static try-compiles, so compiler detection and even
archive creation cannot prove symbol resolution. Parent integration must link
with explicit native libraries, `-nostdlib -static --no-undefined`, inspect the
final ELF for no interpreter/DT_NEEDED, and exercise runtime initialization.
There is no `--unresolved-symbols=ignore-all` escape hatch.

## Pins, licenses and trust

[artifacts.lock](artifacts.lock) fixes URLs and SHA256 for every downloaded
artifact. It is the provenance authority for bootstrap, not a floating tag.

- Ladybird: `197c851802f23cf956800d8dfe5083e18a424490`, BSD-2-Clause at tree root;
  preserve individual notices. Evaluation pin only: IME backport and complete
  both-target build remain unvalidated. Its future vcpkg baseline remains
  `2fa7118fb2ce0c27ab73e08ab1991f4cb67af880`.
- mlibc: `18b69d3716ae68e56c6868abbed8abde9040b14b` (tree declares 7.0.0),
  selected immutable port-development pin, not a claim of tested native libc.
  MIT root license with musl and other incorporated notices in `LICENSE` and
  source files. Its frigg wrap pins `b9ce1199489f25add06d66c5cc355e2c17dbe027`;
  frigg was **not downloaded**. No demo or Linux sysdeps code is selected.
- LLVM compiler/runtime source version: **19.1.1**. Host Clang/LLD/LLVM are
  Ubuntu arm64 `1:19.1.1-1ubuntu1~24.04.2`, privately extracted. Target libc++,
  libc++abi and compiler-rt source archives are upstream `llvmorg-19.1.1`.
  LLVM uses Apache-2.0 with LLVM exceptions and retained third-party notices;
  see each extracted `LICENSE.TXT` and Ubuntu package copyright files.
- CMake 3.30.5, Ninja wheel 1.11.1.1 (binary reports
  `1.11.1.git.kitware.jobserver-1`), Meson 1.5.2: pinned arm64 wheels/Python
  package. CMake BSD-3-Clause, Ninja Apache-2.0, Meson Apache-2.0; retain wheel
  license/metadata and bundled notices.

Trust: GitHub upstream archives over HTTPS, Ubuntu packages whose hashes were
cross-checked by apt during discovery, and PyPI wheels matched to PyPI's SHA256
metadata. Checked-in hashes detect changed downloads; they are not an
independent source audit or reproducible-build proof of the prebuilt host tools.
No target runtime binary is accepted from those Linux host packages. The
complete future dependency-license inventory is not established by this entry.
