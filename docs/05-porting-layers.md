# 05 · Porting layers: running C/C++ software natively without rewriting it

Chromium is ~30 M lines of C++; nobody ports that to Rust. The way existing software gets onto AluminOS natively is the way Managarm, Haiku, Fuchsia and the unikernels did it: **recompile against a libc personality that turns POSIX into function calls, and port the platform backend of each framework once.** Apps are then native components in the single address space (§2 of `02-design-direction.md`) and inherit zero-copy paths without changing their code. Deeper "partial ports" replace hot paths with native API calls incrementally.

## Layer 1 · POSIX personality as a library

A libc whose "syscalls" are direct calls into AluminOS components. Two realistic bases:

- **mlibc** (Managarm's libc): explicitly designed to be ported to new kernels via a `sysdeps/` directory; already hosts Mesa, Weston, Xwayland, KDE Plasma 6, coreutils, GCC on Managarm with "not many changes" because it exposes Linux-isms. Best fit.
- **musl** with its `syscall()` layer replaced by a table of function pointers. Smaller but more Linux-shaped.

What the personality must provide for the hard cases (Chromium's checklist, from the gVisor compatibility table and the FreeBSD port): `mmap/mprotect` with W^X transitions (V8 JIT), `futex`, `clone` as real threads, `epoll/eventfd/timerfd`, `memfd`/shared memory, `pipe`, `socketpair`/Unix sockets, `inotify`, `getrandom`, `/proc/self/*` minimal emulation, signals (safepoint-style delivery is fine). Not provided: `fork` (Chromium runs with `--no-zygote --single-process` or `--in-process-gpu`; Node/Bun don't fork), namespaces, seccomp (`--no-sandbox`).

**Zero-copy inside POSIX semantics.** `read()` into a caller buffer must copy by contract, but `mmap(file)` maps the page cache directly, `sendfile`/`splice` are pointer moves, and `recv` into a registered buffer is a ring handoff. The personality additionally exports AluminOS-native entry points (`al_read_borrow`, `al_queue_own`, `al_scene_node_*`) so a partial port can swap hot paths one call at a time. That is what "partial port" means in practice: compile unchanged, profile, replace the top three paths with native calls.

Covers directly, with little or no patching: ffmpeg, mpv (via SDL/own backend), SQLite, curl, OpenSSL, git, tmux, compilers, Python, Lua, most CLI software, Mesa, Skia.

## Layer 2 · Framework platform backends (port once, every app follows)

Every major toolkit has a pluggable platform layer. Writing the AluminOS backend for each is a few thousand lines and makes the whole app class native with zero app changes:

| Framework | Pluggable layer | What the AluminOS backend maps to | Unlocks |
|---|---|---|---|
| Qt 6 | QPA plugin (`QPlatformIntegration`, `QPlatformWindow`, `QPlatformInputContext`, clipboard, drag) | window → scene-graph node tree or texture node; Qt RHI → Vulkan on NVK; input context → system IME; clipboard → system clipboard | Qt apps, your derp-media-client shell, Qt WebEngine (with Layer 3) |
| GTK 4 | GDK backend (siblings: wayland, x11, win32, macos, broadway) | surface → scene node; GSK Vulkan renderer → NVK; `GdkClipboard`, IM module → system | GNOME-stack apps, Nautilus-class tools |
| SDL3 | video driver + audio backend | window → texture node, Vulkan surface → NVK, audio → mixer ring, game controllers → HID | games, emulators, mpv |
| Flutter | embedder API (designed for exactly this) | compositor callbacks → scene nodes, Impeller → Vulkan on NVK | Flutter apps |
| winit / wgpu (Rust) | platform module | scene node + input router | Rust GUI apps (Zed-style, Iced, egui) |
| libuv | `src/unix` platform ops | epoll emulation from Layer 1 is enough; later native event queue | Node, Electron's main process |
| Skia | `GrDirectContext` Vulkan | NVK | anything on Skia (Chromium, Flutter, Android-derived) |

Precedent: Fuchsia carried Flutter, Chromium (Ozone), and Dart; Haiku has Qt and GTK; SerenityOS ran Qt; Redox landed GTK3 for Orbital in mid-2026.

## Layer 3 · Chromium

Chromium's own abstraction layers make a port possible without a fork of the engine:

- **Ozone platform** (`//ui/ozone/platform/*`): existing siblings are wayland, x11, drm, headless, and formerly `flatland` for Fuchsia. A `platform/aluminos` implements windows, input, cursor, IME (`ui::InputMethod` bridge), clipboard, drag/drop. ~10–20 K lines judged by the Wayland platform.
- **Toolchain/OS target** in `//build` and `base/` (Fuchsia's removed port, in git history until early 2024, is the template: `base/fuchsia`, `build/config/fuchsia`).
- **GPU**: ANGLE and Skia Graphite on Vulkan via NVK; `--in-process-gpu`.
- **Process model**: `--single-process` or in-process Mojo. Site isolation is lost, which is acceptable for a single user who opted out of security.
- **Sandbox**: `--no-sandbox`; the seccomp policy code compiles out.
- **Network**: Chromium's own HTTP/QUIC stack over Layer 1 sockets.

Cost calibration: FreeBSD maintains Chromium with ~1,000 patches and one or two people; Google maintained the Fuchsia port with a team. With agents writing the Ozone platform and the build target, the initial port is weeks; the tail is tracking a 4-week Chromium release cadence or freezing a version (fine for one user; web compatibility drifts slowly).

**Electron and VS Code** = Chromium (Layer 3) + Node (libuv on Layer 1). Both follow once Chromium builds.

## Where ported apps actually become better than on Linux

Honest accounting. Chromium's own bottlenecks (JS, style, layout, paint) are CPU-bound inside Chromium and do not change. What changes:

1. **Correctness bugs disappear structurally**: IME (one system IME, no text-input protocol versions), fractional scaling at 1.6 (the scene graph renders at device pixels; no XWayland blur), clipboard and drag/drop (one system service), global shortcuts, window placement, session restore. This is the class of bug that motivated the project.
2. **Compositing path**: Chromium's viz output surface becomes a texture node sampled by the renderer at its per-output latch point; video decode output becomes its own overlay texture node, zero-copy end to end (Linux achieves this only partially via dmabuf subsurfaces, and inconsistently across compositors). One fewer process and protocol in the input-to-photon path; same or lower latency than Wayland, never higher.
3. **Memory**: Chromium's dozens of renderer "processes" become threads in one address space: shared page cache, fonts, code pages, no per-process duplication. Expect lower total RSS than the ~15 × 300–700 MB processes measured in `01-machine-and-usage.md`.
4. **I/O**: `mmap`-based file access is page-cache direct; sockets are ring handoffs; no syscall cost on hot loops.
5. **Startup**: a prelinked, LTO-fused image; no dynamic loader resolving hundreds of shared objects per process.
6. **GPU**: NVK is currently ~50 % of NVIDIA's proprietary driver in games on Linux, which for Chromium/Skia workloads is not the limiter; raster and composition at 3×4K are bandwidth-trivial for an AD102.

What does not improve: single-threaded JS speed, layout speed, anything inside V8. Anyone promising Chrome "2× faster" from an OS change is wrong; the win is latency consistency, memory, and the end of the ecosystem bug class.

## Order

1. Layer 1 (mlibc sysdeps) alongside the kernel core; oracle = musl/mlibc test suites, then SQLite, ffmpeg, mpv.
2. SDL3 and winit backends first (small, immediately exercises scene graph + input + Vulkan).
3. Qt QPA (unlocks your own Qt shell and Qt WebEngine later), then GTK4.
4. libuv → Node → Bun; this is where your own Effect/EffectWeb apps run natively.
5. Chromium Ozone platform; then Electron; VS Code.
6. Steam/Proton and CUDA remain in the Linux VM.
