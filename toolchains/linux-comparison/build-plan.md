# ARM Linux VM: engine-matched Ladybird comparison plan

The authorized native ARM Linux build is complete (3479/3479 steps), with
source/config/ELF/link attestation retained under evidence/build. Use the stock Qt
Linux browser inside the actual ARM Linux KVM VM. Do not port the AluminOS
runtime to Linux, mock its callbacks, run a host browser, or describe this as
an identical-binary/kernel-only comparison.

## Engine and source identity

Ladybird upstream commit: `197c851802f23cf956800d8dfe5083e18a424490`, recorded in
`toolchains/cxx/evidence/native-browser/source-provenance.json`. Available copied
source: Spark1 `/home/crab/Projects/AluminOS-cxx-arm/browser-base/native-source/ladybird`;
original retained build/source/dependency material: Spark2
`/home/crab/Projects/AluminOS-cxx-entry`.

The AluminOS build is that revision plus recorded platform adaptations, not a
pristine upstream checkout. Relevant differences:

- AluminOS CMake/platform/WebGL-absence support and native WebView replacement,
  CloneCodec/request/event/timer/image services, interaction/focus notifications,
  anonymous-buffer mapping and quit handling. Linux must choose stock Qt,
  upstream IPC/services and normal Linux mapping branches; AluminOS-specific
  conditional code remains inactive. Do not enable ALUMINOS native/stage flags.
- Native software painting selects `Web::DisplayListPlayerType::SkiaCPU`
  (`personality/libc/browser/NativeView.h:51`). Linux supports the same engine
  painting backend through real `--force-cpu-painting`.
- Active inputs13 retains GC diagnostic12 plus the genuine mlibc/frg aligned
  allocation and capacity-aware reactivation fix. Linux uses its own libc/
  allocator; those mlibc/frg changes are not Linux code. GC diagnostics use an
  AluminOS byte logger and are not directly Linux-linkable. A stock Linux run
  therefore differs in diagnostic I/O overhead; retain this confound rather
  than introduce a fake LibcLog implementation. Any later matching Linux
  diagnostics require a real Linux logging path and separate provenance.
- Font selection/provider and packaged resources must be recorded. Install the
  same Liberation font files/family mappings where practical; a different
  system font inventory is another platform confound.

The existing freestanding archives cannot be relinked as Linux applications:
they target aarch64-unknown-aluminos, custom mlibc/native exports and EL1 TLS.
A fresh Linux engine build is required. Before this work there was no discovered complete Linux
browser build to copy. Closest Linux example is Spark2
`build/host-lagom-tools`: Clang19, Release/O3, LTO OFF, but
`LAGOM_TOOLS_ONLY=ON`; host-browser contains real Linux ARM ICU78.1, simdutf,
AK/code generators, not a complete LibWeb/UI browser.

## Tools, dependencies and Linux Qt

Copy the exact private tools into the isolated VM, retaining binary hashes and
runtime dependencies:

- LLVM/Clang19.1.1, already accepted/pinned; Spark1
  `browser-base/host/usr/lib/llvm-19/bin`. Its runtime libs reside under
  `browser-base/host/usr/lib/aarch64-linux-gnu`.
- CMake3.30.5 and Ninja1.11.1 under `browser-base/host/python` (actual executables
  `cmake/data/bin/cmake` and `ninja/data/bin/ninja`). System CMake3.28.3 cannot
  parse this revision's version9 presets. Source `Meta/find_compiler.py:21`
  accepts Clang>=19, so upgrading to20 would add an unnecessary compiler change.

Use upstream-supported Linux vcpkg plus Ubuntu24.04 system Qt6.4. Root CMake
requires Qt6 Core/Widgets without a higher minimum. Source directly guards
Qt6.5 colorScheme in UI/Qt/main.cpp, Qt6.6 APIs in BrowserWindow.cpp, and Qt6.7
APIs in FindInPageWidget.cpp. Upstream Ubuntu instructions use qt6-base-dev.
The full build now passes with Ubuntu Qt6.4.2; the parent verifies actual UI
behavior in the VM.

The vcpkg builtin baseline is `2fa7118fb2ce0c27ab73e08ab1991f4cb67af880`.
IMPORTANT: its qtbase6.10 override does not mean Linux builds Qt6.10. The actual
qtbase dependencies are filtered to FreeBSD and Windows only. No custom
manifest is needed to use system Qt on Linux.

Actual Linux dependency filters include ANGLE; cpptrace; DBus; Fontconfig;
HarfBuzz[freetype,icu]; APNG-enabled libpng; SDL3 with default features OFF;
and Skia[freetype,fontconfig,harfbuzz,icu,vulkan]. ANGLE and Vulkan-related
manifest dependencies remain even when engine WebGL is disabled or CPU painting
is forced: those flags do not remove manifest dependencies. Preserve the entire
resolved vcpkg manifest/lock and version identities. Important pinned overrides
include Skia144, ICU78.1, SDL3.2.28, FFmpeg7.1.1, Fontconfig2.15.0,
HarfBuzz10.2.0, simdjson4.2.4, simdutf7.4.0 and PNG1.6.50 with APNG.

Stock Ubuntu packages alone cannot satisfy all of these: LibUnicode explicitly
requires ICU78; LibGfx validates APNG support and requires Skia144. Existing
Spark2 downloads contain the exact Ladybird archive and many already-pinned
source tarballs, including ICU78.1, Skia144, SDL3.2.28 and LLVM libc++19.1.1.
Their source cache can reduce fetching but AluminOS-built libraries cannot be
reused as Linux dependencies. No complete vcpkg installation was found during initial inventory; the
authorized VM build has now completed its pinned dependency graph. The
private host-browser prefix can supply compatible host generators/native ICU,
subject to dependency/ABI checks; do not assume it supplies the whole graph.

Install prerequisites only inside the VM: upstream lists build-essential,
autoconf/autoconf-archive/automake/libtool, pkg-config, curl/git, python3-venv,
ccache, nasm, Qt6 base/tools/Wayland, Liberation fonts, DRM/OpenGL development
headers, zip/unzip/tar; PulseAudio development support is optional. No Spark
host package installation is needed.

## Configure and build profile

Use a fresh isolated source/build directory, actual copied Clang19.1.1, native
ARM Linux vcpkg triplet and the existing root CMake supported path. Record the
complete configure/cache/compile commands. Proposed overrides to Release preset:

```
CMAKE_BUILD_TYPE=Release
ENABLE_LTO_FOR_RELEASE=OFF
BUILD_SHARED_LIBS=OFF
BUILD_TESTING=OFF
ENABLE_GUI_TARGETS=ON
ENABLE_QT=ON
ENABLE_WEBGL=OFF
ENABLE_ADDRESS_SANITIZER=OFF
ENABLE_MEMORY_SANITIZER=OFF
ENABLE_UNDEFINED_SANITIZER=OFF
```

Do not blindly accept the named Release preset: its Release_base actually sets
RelWithDebInfo, which lagom_compile_options maps to O2. Explicit Release gives
O3/NDEBUG, matching the measured AluminOS engine. Preserve C++23, no exceptions,
FP contraction OFF and baseline ARMv8 CPU flags where applicable. Disable LTO
explicitly; default Clang Release enables it. Never copy EL1 TP, freestanding,
AluminOS sysroot or no-PIC flags to Linux. Build the real Qt ladybird and its
required WebContent/RequestServer/other services, not merely an archive or
headless utility. Maximum8 compiler jobs, temporary VM8vCPU/32GiB; restore
runtime1vCPU/2GiB before measurement.

C++ standard library is an explicit comparison decision. AluminOS uses
freestanding libc++19.1.1; copied Clang on Ubuntu normally defaults to
libstdc++13. Using the supported Linux default is the fastest path and must be
reported as a confound. Clang version alone does not establish libc++ parity.
Building Linux libc++/libc++abi19.1.1 from existing source tarballs can match its
version, but engine and C++ dependencies must use compatible ABI settings;
system Qt itself is built against libstdc++. Do not mix arbitrary old AluminOS
runtime archives into Linux or claim whole-stack stdlib parity without proving
it. The completed build selected the supported Linux default standard library;
no private Linux libc++ runtime was built.

## Actual VM rendering and benchmark contract

Run the visible stock Qt application on a real VM X11/Wayland session with
`--force-cpu-painting`, physical QMP input, and captured guest display. No
host-browser, offscreen-only or headless score substitution. Headless mode is
useful only for diagnosis: this revision's --window-width/--window-height are
explicitly headless-only. For GUI parity resize/verify actual WebContentView,
not just the outer decorated window. Its update_viewport_size multiplies Qt
widget dimensions by device_pixel_ratio.

AluminOS current content viewport is960x668 device/CSS pixels at DPR1, zoom1
(kernel/src/browser_guest.rs:355), in1024x768 guest output. Match that content
viewport, DPR/zoom, fonts, CPU painting, visible rendering and real start/input.
Keep same pinned QEMU/firmware/host CPU model,1vCPU/2GiB and host placement;
record Linux desktop/compositor services consuming resources within that limit.

Benchmark: unchanged official Speedometer2.0, WebKit revision
`67c14ad5dc159daa71b48d3a5a6d354edd87d7b2`, tree
`130bc122746cfd3e79aa4485fd02091ce281c4a6`, manifest
`72aaeb45e871aacc65a3cc062254be8f6c23a4cb5f8e201f86292d18b8415c2f`.
Use the same actual static server/assets/origin and default10iterations,
16suites*3steps*10=480steps. Retain official result, all iteration values,
serial/process logs, guest screenshots and input evidence. Do not change
benchmark JS, inject result/observer scripts or call a screenshot completion.

## Interpretation and next authorized phase

Linux glibc/syscalls/scheduler/TLS/allocator, Qt UI and upstream multiprocess
services differ from AluminOS's mlibc/frg, single-owner native port and in-kernel
services. Even matched LibJS/LibWeb revision, optimization and software painter
therefore give an engine-matched OS/platform comparison, not a kernel-only
experiment or identical binary. Report source/platform/stdlib/dependency and
instrumentation differences alongside scores.

Parent handles VM/integration and assigns actual build after the VM is ready.
The initial feasibility phase was read-only. The subsequently authorized VM
build is complete; benchmark execution and visible UI verification remain with
the parent. Exact deliberate source differences are retained in the attestation.

## Implementation staging checkpoint

Exact source archive SHA256
`8016ade99c0cc7890da3ca3243a99ce7040930a6664e5228c0522f5363b4ab24`
and private tools are now staged on Spark3 at
`/home/crab/Projects/AluminOS-linux-comparison/build-staging`; full tool inventory
and identity are in evidence/build. Build scripts/profile live in build/.
Linux default system libstdc++ was selected explicitly for this comparison.

Inspection of the pristine archive showed ENABLE_WEBGL was not originally a
CMake option. The implementation therefore retains the accepted CPU feature
patch and an isolated portable subset, rather than passing an unused flag.
The six-file subset excludes native/backend/stage changes and exports the
conditional Canvas header macro consistently to LibWeb consumers. It passes
fuzz0 dry-run on the exact archive and subsequently passed the full Qt/service
compilation. Both accepted patch and subset are pinned in profile.

At that historical checkpoint nothing had been installed or compiled. Parent
subsequently supplied
the verified isolated VM SSH connection and temporary build profile; the
VM-only script completed successfully. Parent retains VM control and final runtime measurement.

The authorized VM build completed on the temporary8vCPU/32GiB profile, with
signed Ubuntu Qt/build/desktop prerequisites installed. Two concrete build-tool
failures were diagnosed and retained: missing official Linux toolchain processor
setup in the compiler chainload, and the vcpkg-make empty-filter comparison that
removed configure defaults/gperf's intended prefix under CMake3.30. The latter
is a one-line separately pinned helper overlay; no baseline/compiler upgrade.
The exact portable FontPlugin derivative09 fix is also in the engine profile.
Actual benchmark execution remains the parent's responsibility after building.

## Final build outcome

Full native Linux build PASS3479/3479. Six genuine AArch64/Linux ELF binaries
and their dynamic dependencies were verified with LD_LIBRARY_PATH unset.
Attestation checked19366 original archive files; exactly the7 intended portable
WebGL/font source files differ. Release/O3, noLTO, CPU feature absence and native
host/target classification are proven from actual commands/configuration.
Ladybird is build/bin/Ladybird; WebDriver is build/bin/WebDriver; required
services are in build/libexec. See evidence/build/README.md for hashes and
complete failure/config/stdlib/dependency provenance. All compiler and VM
metadata processes have stopped; parent owns the runtime comparison.
