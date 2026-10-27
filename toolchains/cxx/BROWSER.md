# Native browser compilation: Unicode, JS and Web prerequisites

**Current native milestone:** both targets build 25 Ladybird archives, including
full LibWeb (2,139 objects), native in-process LibWebView (eight) and Requests
(two). Strict whole-Web/frontend links retain only the documented personality
and browser imports, with no IPC symbols or other unresolved helpers. Runtime
execution remains pending parent services. See
[native handoff and commands](../../personality/libc/BROWSER-NATIVE.md) and
[native evidence](evidence/native-browser/README.md). The `native-browser` stage
builds both Web and the native frontend without a serialized endpoint generator.

The following records the **preceding CPU dependency milestone** and its setup.

Both native targets then built **22 complete upstream Ladybird archives**: the
previous 19 plus LibGfx (59 members), LibHTTP (10) and LibMedia (21). The CPU
closure includes real PNG/APNG, JPEG, WebP, AVIF/dav1d, JPEG XL, Brotli/WOFF2 and
FFmpeg libraries. There are also eight LibWeb syntax/entity objects, three
TextEncoder/binding objects and **four real canvas/binding objects**. These are
explicitly not LibWeb.a.

**WebGL is disabled for AluminOS.** Context requests use the normal nullable
binding result; 2D code is preserved. The real generators omit WebGL constructors,
prototypes and exposure. No ANGLE target, null renderer or success stub exists.
CPU raster Skia includes real path operations; GPU-only YUV conversion remains
unavailable. Full Web configuration then stopped at the typed worker-service binding
seam, rather than ANGLE. Full LibWeb/LibWebView were then unbuilt.

Strict whole-Gfx/HTTP/Media links each retain 108 personality imports plus 11/2/6
legacy `IPC::` symbols respectively, with no other gaps on either architecture.
The earlier 19-library audit retained only 108 personality imports. These are
**failing links**, not runtime success. No LibIPC archive/socket service frontend
is built. See [native service seams](../../personality/libc/BROWSER-SERVICES.md),
[the unchanged libc ABI](../../personality/libc/RUNTIME-ABI.md) and
[current evidence](evidence/web-cpu/README.md).

## Reproduce on Spark 2

Requires the existing ADR 0018 workspace, private host tools, native sysroots and
cached pinned sources. Never bootstrap over patched sources. From the checkout:

```sh
rsync -a --exclude=evidence toolchains/cxx/ spark-2:Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/
rsync -a personality/libc/ spark-2:Projects/AluminOS-cxx-entry/recipe/personality/libc/
ssh spark-2 'set -e
  cd ~/Projects/AluminOS-cxx-entry
  recipe=$PWD/recipe/toolchains/cxx
  python3 "$recipe/web-cpu-prepare.py"
  for stage in host-deps host-tools icu-host gn-host gperf-host; do
    bash "$recipe/browser.sh" "$stage"
  done
  for arch in aarch64 x86_64; do
    for stage in cxx-localization icu simple-deps openssl js web-deps font-deps skia-fonts sdl web-prerequisites image-deps ffmpeg gfx media web-syntax; do
      bash "$recipe/browser.sh" "$stage" "$arch"
    done
    python3 "$recipe/webgl-check.py" "$arch"
    python3 "$recipe/web-cpu-audit.py" "$arch"
  done
  python3 "$recipe/browser-patch-check.py"'
```

`CXX_WORK` selects the isolated absolute workspace; `CXX_JOBS` is 1–8, default 8.
Scripts enforce Spark 2's hostname. Builds/generators are sequential stages with
at most 8 jobs; no local compilation, system package changes, QEMU or agents.
The older `native.sh runtimes` defaults to the historical localization-disabled
configuration: use `cxx-localization` here, or explicitly set CXX_LOCALIZATION=ON.

`browser-prepare.py` checks every archive SHA256, extracts absent trees only,
applies exact patches or verifies the reverse first, and rejects unexpected
patch state. It never uses git-sync-deps or a whole vcpkg checkout. The public
suffix snapshot is locked, network downloads in Ladybird are disabled, and Meson
wrap downloads are forbidden. `browser-patch-check.py` reconstructs only touched
files from the archives and compares the complete ordered patch result byte for
byte with working source files.

A retained diagnostic stage deliberately fails at the current full-Web boundary:

```sh
ssh spark-2 'bash ~/Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/browser.sh web-full-probe aarch64'
```

It uses a separate build directory; Fontconfig, native CPU Skia and SDL are found,
then upstream LibWeb reaches worker endpoint generation. The x86-64 result is
identical: the port explicitly refuses the serialized native service generator.
See the concrete feature/transport work in [ADR0020](../../adr/0020-browser-engine-closure.md).

## Configuration and limits

- ICU 78.1 includes its real little-endian Unicode 17 data archive. A host ICU
  builds packaging tools; native genccode output matches each target's ELF machine.
  Threads/timezone/mmap checks use verified target libc definitions where a full
  link cannot yet succeed. Availability does not prove native adapter behavior.
  No loader/popen dependency is claimed; unused tools/tests/ICU stdio are omitted.
- libc++ localization uses its genuine default character table for AluminOS.
  No exceptions, filesystem or random_device are enabled. ICU supplies browser
  internationalization; mlibc's limited locale behavior is not full named-locale
  support merely because libc++ now compiles.
- OpenSSL 3.5.3 uses generic upstream C crypto, pthreads, no assembly/dynamic
  modules/async engine. A strong getentropy reference requests at most 256 bytes
  per upstream pool iteration. Entropy remains a real personality obligation.
- libxml2 uses its real ICU encoding backend instead of absent iconv. SQLite's
  unchanged official amalgamation has real POSIX VFS/threading and no extension
  loader. No database or filesystem operation has been exercised.
- FreeType supports the compiled normal font formats and zlib, but its optional
  Brotli/WOFF2, PNG bitmap and bzip2 integrations are off. HarfBuzz uses ICU and
  FreeType; GLib/Cairo/introspection/tools/tests are off. Fontconfig uses real
  Expat and config paths `/res/fonts`, `/etc/fonts`, `/var/cache/fontconfig`.
  Font resources and cache initialization remain native resource work.
- Skia has real CPU raster, Fontconfig/FreeType font managers, SkShaper and
  SkUnicode; GPU/PDF/Skottie/SVG and optional external image codecs are off.
  The original BMP/WBMP code remains. Browser image codecs are separate pending
  dependencies; these settings do not establish complete image/font support.
  `SK_BUILD_FOR_UNIX` chooses generic personality APIs, never a Linux target.
  Without malloc_usable_size, upstream's requested-size accounting path is used.
  The pinned vcpkg path-edit compatibility patch is preserved. AluminOS selects
  the real upstream stdio debug implementation. No debug or allocator stub exists.
- SDL3 is static, with its real pthread/timer implementations and virtual gamepad
  path; audio/video/render/camera/sensor/haptic and ELF replacement/loading are
  off. Unsupported loader calls use upstream error behavior. No device backend
  or SDL_Init success has been demonstrated. It reports AluminOS, not Linux.

`AluminOSSkiaConfig.cmake` describes actual installed CPU/font archives and their
header/feature settings; it does not advertise GPU support. Host Linux libraries
serve host tools only. Both native sysroots contain no shared objects.

## Provenance, cost and evidence

[Browser lock](browser-artifacts.lock) and [CPU dependency lock](web-cpu-artifacts.lock)
add exact hashes/URLs to the earlier
artifact locks. Ladybird's older source pin remains provisional pending IME
backport and browser-level acceptance. Freetype/Expat follow its vcpkg baseline;
manifest overrides select HarfBuzz 10.2.0, Fontconfig 2.15.0 and the other versions.
This is a custom native build of those source versions, not a claim that every
vcpkg feature or patch has been adopted.

Host Clang/LLD 19.1.1, CMake 3.30.5, Meson 1.5.2 and the previously pinned Ninja wheel
are reused. Genuine LagomTools, ICU tools, gperf 3.1 and GN are built locally on
Spark 2. GN source is pinned to 938087829fcbcc8fd87835ee301dd522c7637685; archive
builds omit git position stamping, so its binary honestly reports `0 (UNKNOWN)`.
The source checksum, not that version string, identifies it.

Retained workspace sizes near completion: build 1.6 GiB, source 1.2 GiB,
sysroots 439 MiB, browser host prefix 124 MiB, downloads 453 MiB, plus the older host
prefix. Builds took minutes per large stage; investigation/configuration took
longer. No 50 GiB closure was fetched. [Evidence](evidence/browser/) includes real
archive manifests, failing strict links, generated-output inventories, compiler
failures before fixes and clean patch reconstruction. Full build logs stay on
Spark 2; excerpts carry full-log hashes for provenance.

## CPU image/media continuation

`web-cpu-prepare.py` reuses verified downloads and preserves patched trees. The
additional source archives total about 49 MiB. Workspace sizes after this step:
build 1.9 GiB, source 1.4 GiB, sysroots 530 MiB, downloads 502 MiB plus host tools.
No full browser closure or target executable was built. `browser-audit.py` and
`evidence/browser` retain the earlier 19-library milestone; use `web-cpu-audit.py`
for the expanded closure.

The APNG 1.6.50 patch is the exact upstream patch selected by pinned vcpkg port
tree `54b6eefbef1cb0f477c6eb54e2236badd140feea`; its compressed SHA512 was checked
against that portfile. The patch is stored under personality/libc/patches and is
reconstructed against the pinned PNG source. FFmpeg 7.1.1 selects genuine generic
C AAC/FLAC/MP3/Opus/PCM/Vorbis/VP8/VP9/H.264 decoders and matching listed demuxers/
parsers; network, devices, programs, assembly and external codec autodetection
are off. This is a limited codec profile, not all vcpkg FFmpeg features. Audio
output uses upstream unavailable-platform errors. Decode/playback has not run.

FFmpeg function checks compile actual target probes and require definitions in
native libc before accepting availability. `getauxval` is deliberately excluded:
these kernel components have no ELF process auxiliary vector. Final strict links
verify no loader helper or missing codec implementation was silently accepted.
The H.264 source selection includes its real upstream AOM film-grain helper.

Additional licenses: Brotli MIT; WOFF2 MIT; libjpeg-turbo IJG/BSD-style/zlib terms
by file; libpng/APNG libpng license; WebP/dav1d BSD-style notices; libavif BSD-2;
Highway Apache-2.0; JPEG XL BSD-3 with bundled dependencies; its exact skcms
submodule is BSD-style. FFmpeg's selected configuration reports LGPL-2.1-or-later;
static distribution must satisfy source/relinking obligations. Preserve original
notices, including bundled codec/data notices; source hashes are provenance, not
an independent audit or browser acceptance.
