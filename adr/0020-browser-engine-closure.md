# ADR 0020: compile native JS/Unicode and the CPU Web prerequisites

Date: 2026-10-26. Status: compiled on both targets; runtime untested, full Web
feature/transport integration pending. Scope is toolchains/cxx, personality/libc
and the port plan. No kernel, architecture or policy changes.

## CPU continuation: WebGL unavailable, 22 archives

The AluminOS configuration now defaults `ENABLE_WEBGL=OFF` and rejects enabling
it without a backend. HTMLCanvasElement/OffscreenCanvas retain real 2D behavior;
WebGL requests return the normal nullable result without changing context mode.
WebGL implementation sources, generated constructors/prototypes and exposed
interfaces are absent. The genuine generators consume a configured IDL mirror
with only the canvas result types narrowed. Original source IDLs and enabled
WebGL builds remain intact. No ANGLE target, GPU null renderer or fabricated
successful context is provided.

The focused red check initially failed because WebGL was not disabled. Both
native targets then compiled the actual two canvas implementations and their two
binding objects; generated binding checks confirm nullable results and absent
WebGL exposure. This is compile/generated-code verification, not a running DOM
test: native heap/TLS/services are still prerequisites for execution.

LibGfx (59 members), LibHTTP (10) and LibMedia (21) now also compile on both
targets, bringing the complete Ladybird archive count to **22**. Real image/font
and software media dependencies were added with pinned sources. The current
manifest inspects 71 archives per architecture (22 engine plus 49 dependencies),
4,873 AArch64 / 4,765 x86-64 native ELF relocatable members. No shared target
objects or host-header paths were accepted.

| Strict whole-root link, both targets | Personality imports | Other unresolved |
| --- | ---: | --- |
| LibGfx | 108 | 11 existing `IPC::` symbols |
| LibHTTP | 108 | 2 existing `IPC::` symbols |
| LibMedia | 108 | 6 existing `IPC::` symbols |

All links exit 1, without symbol suppression or section GC. Final checks reject
any non-personality, non-IPC undefined symbol. The earlier zero-other result
below applies to the original 19-library closure, not these larger roots.
No LibIPC implementation/service frontend is built. Existing library serializers
are unresolved port seams, not an accepted native transport.

Strict links exposed and drove fixes for real CPU path operations omitted from
Skia's no-GPU/no-PDF graph, GPU references retained by LibGfx runtime branches,
an omitted upstream FFmpeg H.264 film-grain helper, and a loader-dependent
`getauxval` probe. CPU Skia now includes upstream path operations. LibGfx uses
real raster images and rejects unavailable GPU-only YUV conversion. No fake
GPU symbols are supplied. Native FFmpeg feature checks require actual libc
function definitions plus target compilation; they explicitly exclude process
auxiliary vectors because no process startup stack exists here.

Both full-Web configurations now pass ANGLE's former boundary and stop at
`compile_ipc(Worker/WebWorkerClient.ipc ...)`. The port deliberately rejects
serialized native service generation. Full LibWeb/LibWebView remain unbuilt;
see the [exact parent service handoff](../personality/libc/BROWSER-SERVICES.md).
This is the next substantial port, rather than another missing image package.

Additional source pins and licenses, the supported codec subset, reproduction
commands and resource usage are in [BROWSER.md](../toolchains/cxx/BROWSER.md) and
[web-cpu-artifacts.lock](../toolchains/cxx/web-cpu-artifacts.lock). The PNG/APNG
patch matches vcpkg's exact 1.6.50 patch digest; JPEG XL's skcms submodule is
pinned to `42030a771244ba67f86b1c1c76a6493f873c5f91`. New evidence includes original
failures, final strict links, compiler/configuration records and clean patch
reconstruction: [CPU evidence](../toolchains/cxx/evidence/web-cpu/README.md).

## Original 19-library outcome

The provisional Ladybird revision 197c851802f23cf956800d8dfe5083e18a424490 now
produces 19 complete original library targets on genuine AluminOS triples:
AK, CoreMinimal, Core, FileSystem, Unicode, TextCodec, Regex, URL, Crypto, Syntax,
GC, JS, Compress, TLS, DNS, Threading, Wasm, XML and Database.

| Artifact/check | AArch64 | x86-64 |
| --- | ---: | ---: |
| LibJS members | 269 | 269 |
| LibUnicode members | 19 | 19 |
| Full JS strict link | 108 personality imports; 0 others | 108; 0 |
| All 19 Ladybird archives strict link | 108 personality imports; 0 others | 108; 0 |
| Whole CPU/font Skia strict link | 107 personality imports; 0 others | 107; 0 |
| Whole static SDL strict link | 107 personality imports; 0 others | 107; 0 |
| Actual native archives inspected | 45 | 45 |
| Native ELF relocatable members | 3,873 | 3,765 |
| LibWeb syntax/entity objects | 8 | 8 |
| TextEncoder and generated binding objects | 3 | 3 |
| Genuine generated Web binding headers | 1,093 | 1,093 |

Every strict link exits 1; no unresolved-symbol suppression, section GC or fake
provider is used. Whole-archive roots select the stated complete target(s), then
real static dependencies resolve in a group. Passing the audit means the exact
remaining link boundary was checked. No executable browser/runtime is claimed.
The syntax and binding targets are OBJECT libraries, not a counterfeit LibWeb.a.

The complete host WebIDL/CSS/entity generators are built and run. Missing
ServiceWorkerRegistrationPrototype.h in the first encoding probe was resolved
by generating the real complete header graph, not adding placeholder headers.
The generated binding implementation target is excluded from the default build;
only the explicitly named three encoding objects were compiled.

## Native boundary

The existing 108 imports remain the [personality C FFI](../personality/libc/RUNTIME-ABI.md).
They must be implemented inside personality/libc and translated to typed owned
memory/file/thread services. They are not kernel POSIX functions. No new native
adapter ABI is invented here. LibCore's existing Unix sources compile, but its
event loop/process/socket bootstrap is not thereby the native component runtime.
No LibIPC archive or serialized service endpoint implementation is built.

The compiler/sysroot rules retain AluminOS system/triples, x86 no-red-zone/kernel
model, AArch64 AAPCS64/TPIDR_EL1, explicit target headers and static archives.
There is no __linux__ compatibility definition or Linux target object/loader.
Ordinary POSIX inside dependency implementations remains a personality concern.
The existing TCB/canary/constructor contract and ARM low 48-bit JS/GC allocation
requirement remain prerequisites for execution, not results of these builds.

## Port decisions validated by compilation

1. ICU 78.1 uses a new AluminOS configure/make fragment derived from upstream's
   generic ELF rules. Its actual data is packaged with host ICU tools into each
   target archive. The unknown-OS configure error is fixed without changing the
   target to Linux. Cross availability caches are backed by actual libc symbol
   definitions: missing parent adapters must not make configure invent a lack
   of mkstemp, timezone, mmap or pthread APIs. Runtime correctness remains untested.
2. simdjson exposed the old localization-disabled libc++ limitation. Enable real
   libc++ localization and its default character table, with no new fake ctype
   definitions. The earlier no-exceptions/no-filesystem/no-random_device choices
   remain. ICU, rather than libc's limited named locales, serves browser Unicode.
3. OpenSSL uses an explicit AluminOS generic-C target, static pthread support and
   real getentropy, with no dynamic modules, async engine or platform assembly.
   Its strong entropy reference is chunked to mlibc's 256-byte API limit; failures
   propagate. No `/dev/urandom` or weak-symbol fallback pretends to provide entropy.
4. Zlib's upstream SHARED target became a second libz.a on a static-only platform.
   The AluminOS branch builds the genuine static source list once. libxml2 uses
   its existing ICU backend because this sysroot has no iconv. SQLite compiles
   the official unchanged amalgamation with real POSIX VFS and threads, excluding
   the extension loader. Database and network semantics were not exercised.
5. FreeType, HarfBuzz, Expat and Fontconfig compile. Target symbol checks fix
   Fontconfig's false-negative mkstemp/random detection. gperf is built as a host
   generator with its supported C++11 dialect. Optional FreeType Brotli/WOFF2,
   PNG bitmap and bzip2 support remain off, not fabricated.
6. Skia 144 builds CPU raster and real font/shaping modules. Its generic requested
   allocation-size fallback avoids assuming malloc_usable_size exists. The real
   stdio debug implementation fixes the observed SkDebugf linker error. Explicit
   target include paths replace a hardcoded host HarfBuzz path. The exact pinned
   vcpkg SkPath edit-method compatibility patch is applied. No GPU or external
   image-codec support is advertised by the native CPU package.
7. SDL3's first compile reached `#error Please define your platform` in dynapi.
   AluminOS identity and a static/no-loader selection fix it. The real pthread
   and Unix timer sources compile; audio/video/render/camera/sensor/haptic are
   off. Virtual gamepads are compiled, but actual initialization/devices are not
   tested. Dynamic object loading follows upstream unsupported-operation errors.

Detailed [commands/configuration](../toolchains/cxx/BROWSER.md) and
[evidence](../toolchains/cxx/evidence/browser/) are reproducible using cached
sources on Spark 2, max 8 jobs. No unchanged old ABI/runtime test suite was rerun;
new archive/strict-link/header checks cover the changed closure. Clean reconstruction
of every touched upstream file matches the ordered patches byte for byte.

## Original ANGLE boundary and transport work

At the preceding milestone, both full-Web configurations found Fontconfig, native CPU Skia and SDL, then
fail in LibWeb/CMakeLists.txt at the mandatory ANGLE lookup:
`Package 'angle', required by 'virtual:world', not found`. No fake imported target
was substituted. ANGLE's native EGL/window/GPU integration is a platform choice,
not supplied by CPU raster compilation. The existing force-CPU-painting runtime
option does not remove WebGL's compile/link dependencies.

The CPU continuation above implements the first two feature gates identified here:

- Gate ANGLE lookup/linking and the WebGL implementation selection in LibWeb's
  build graph. Update `HTML/HTMLCanvasElement.cpp` and `HTML/OffscreenCanvas.cpp`
  context creation so requesting unsupported WebGL yields the normal null result.
- Gate the corresponding IDL exposure/intrinsic registration as well as C++
  context variants/references. Leaving every generated WebGL prototype registered
  still retains its implementation. Do not provide successful null-renderer
  contexts, invented capabilities or empty EGL archives. A real GPU backend can
  later enable the feature. This list identifies the initial seam, not a proven
  complete call-site patch.
- `Services/WebContent/main.cpp` currently aborts when SDL_INIT_GAMEPAD fails.
  For unavailable physical gamepads, explicitly gate that startup requirement
  and preserve honest no-device query/event behavior. Compiled virtual support
  is not evidence that native controller input works.
- Retain upstream unavailable audio-output behavior; do not invent successful
  playback. The unconditional LibMedia/FFmpeg software closure and the remaining
  image codecs still need real target builds, or explicit unsupported-format
  feature gates. CPU painting alone does not remove these dependencies.

The other substantial seam is mandatory native component transport:
LibWebView's `.ipc` generators, helper-process bootstrap and LibRequests' response
FD stream must become typed owned calls/chunks. Build-only success with serialized
LibIPC would not satisfy that requirement. `MessagePort`/structured-clone engine
semantics must be distinguished from a native service wire protocol; do not
remove web-platform serialization algorithms indiscriminately. No frontend or
process-collapse rewrite was attempted in this compilation step.

After that feature/transport selection, resume the real LibGfx/LibMedia/LibWeb
closure and external curl/OpenSSL HTTPS integration. Keep missing native symbols
as errors. The parent can independently integrate a smaller genuine AK/JS boot
component using section GC, but still must establish heap, TLS, constructors,
thread lifecycle and actual service adapters. Full browser acceptance and the
older pin's IME backport remain open.

## Source pins, licenses and trust

[Browser artifact lock](../toolchains/cxx/browser-artifacts.lock) records exact
URLs/SHA256; previous mlibc/LLVM/Ladybird pins are unchanged. Additional versions:
ICU 78.1; simdjson 4.2.4; libtommath 1.3.0; OpenSSL 3.5.3; zlib 1.3.1;
libxml2 2.13.8; SQLite 3.50.4; FreeType 2.13.3; Expat 2.7.3; HarfBuzz 10.2.0;
Fontconfig 2.15.0; SDL3 3.2.28; gperf 3.1.

Skia 144 is commit ee20d565acb08dece4a32e3f209cdd41119015ca from the pinned vcpkg
baseline 2fa7118fb2ce0c27ab73e08ab1991f4cb67af880. PublicSuffix is snapshot
b3b679163072581b2c8afcc8b94c79772fa5c679, frozen at/before the candidate date.
Host GN is 938087829fcbcc8fd87835ee301dd522c7637685, built from verified source;
its no-git-position binary reports `0 (UNKNOWN)`. Existing private Clang/LLD 19.1.1,
CMake 3.30.5, Meson 1.5.2 and pinned Ninja are reused. No apt/sudo/system changes.

ICU data/code uses Unicode License V3 with included notices; simdjson and OpenSSL
use Apache 2.0; libtommath uses Unlicense/public-domain terms; zlib and SDL use
zlib-style licenses; libxml2/Expat/Fontconfig use MIT-style terms; HarfBuzz uses
Old MIT plus individual notices; SQLite's amalgamation disclaims copyright.
FreeType offers FTL or GPLv2: retain the selected FTL notice/attribution for a
permissively licensed distribution. Skia/GN are BSD-style with bundled third-party
notices, including skcms. PublicSuffix data is MPL 2.0. gperf is a GPLv3-or-later
host tool, not a target library. Earlier LLVM/mlibc/freestanding-header license
obligations still apply. Preserve all per-file and data notices.

This custom native recipe matches chosen source versions, not every vcpkg feature
or patch. SHA256/HTTPS pins provide provenance, not an independent source audit.
No prebuilt Linux target runtime is accepted. Retained build/source/sysroot/cache
space is about 4 GiB including earlier work; no full 50 GiB browser closure was fetched.
