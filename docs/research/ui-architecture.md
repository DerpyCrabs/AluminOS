# Research · Display server / UI architecture (agent report, 2026-10-26)

Date: 2026-10-26. Where a primary source could not be retrieved the report says so.

---

## 1. Concrete pain points of the Linux desktop stack (2024–2026)

**Three Wayland dialects.** Users and developers describe the ecosystem as "fundamentally 3 kinds of wayland: KDE, Gnome and wlroots" ([Arch BBS](https://bbs.archlinux.org/viewtopic.php?id=293637)); an LWN commenter notes screenshots alone have "at least 3 different mechanisms depending on whether you are using GNOME, KDE or wlroots" ([LWN](https://lwn.net/Articles/1030858/)). Hyprland adds a fourth: its own protocol set (`hyprland_toplevel_export`, `hyprland_global_keybindings`, `hyprland_focus_grab`, `hyprland_ctm_control`, `hyprland_surface`, `hyprland_lock_notify`, `hyprland_toplevel_mapping`, `hyprland_input_capture`, `hyprland_workspace_image_capture_source`) ([hyprland-protocols](https://github.com/hyprwm/hyprland-protocols)). Drew DeVault's stated rationale for wlroots ("modular tools with which you build the Wayland compositor yourself", to let "a more diverse Wayland ecosystem flourish") is the origin of this diversity ([drewdevault.com](https://drewdevault.com/blog/Why-rewrite-wlc/)). Governance friction is real: the Hyprland lead was barred from freedesktop projects in 2024 ([desdelinux](https://blog.desdelinux.net/en/the-creator-of-hyprland-was-banned-from-freedesktop-and-is-now-banned-from-contributing-to-the-project/)).

**The canonical complaint list.** probonopd's "Think twice about Wayland" gist, still updated in 2026, has headings including: screen recording, screen sharing, in-home streaming, xdotool/automation, global hotkeys, password-manager auto-type, setting window position, windows raising themselves, drag and drop, xclip, global menus, window icons, server-side decorations, color management, DRM leasing, Redshift, GUI-as-root, Xpra ([gist](https://gist.github.com/probonopd/9feb7c20257af5dd915e3a9f2d1f2277)). Nate Graham's rebuttal: "breaking everything" means "not everything is fully ported yet" ([pointieststick](https://pointieststick.com/2023/12/26/does-wayland-really-break-everything/)). Both are right; the gist is a list of things a from-scratch OS must simply provide natively.

**Decorations.** Mutter deliberately does not implement `xdg-decoration`; issue #217 was closed and locked, and #2342 notes "most qt and electron applications need xdg-decoration to display server side decoration" ([mutter #2342](https://gitlab.gnome.org/GNOME/mutter/-/issues/2342)). The spec permits refusal, so every toolkit ships a CSD fallback.

**Screen capture.** Native capture requires PipeWire + xdg-desktop-portal + a per-compositor backend + D-Bus session activation. Failure modes seen in 2025–2026: OBS missing the PipeWire source when `xdg-desktop-portal-hyprland` is absent ([Arch BBS](https://bbs.archlinux.org/viewtopic.php?id=304059)); "Failed to start screencast, denied or cancelled by user" with no prompt shown ([FreeBSD forums](https://forums.freebsd.org/goto/post?id=677479)); portal not starting because `graphical-session.target` was never activated ([Arch BBS, June 2026](https://bbs.archlinux.org/viewtopic.php?id=313895)). Five processes and two IPC systems to grab pixels the compositor already has.

**Global shortcuts.** Only standardized in xdg-desktop-portal 1.16 ([Flathub](https://discourse.flathub.org/t/portals-1-16-0-release-is-out/3404)); Electron needs a Chromium feature flag ([Electron docs](https://www.electronjs.org/docs/latest/api/global-shortcut)); KDE's 6.7.4 backend broke apps that did not re-call `BindShortcuts` each session ([1Password community](https://www.1password.community/developers-69/linux-kde-wayland-global-shortcut-ctrl-shift-space-does-not-work-after-1password-restarts-25707)).

**Color management / HDR.** `color-management-v1` merged 13 Feb 2025 after ~5 years and 800+ review comments ([Phoronix](https://www.phoronix.com/news/Wayland-CM-HDR-Merged)); Hyprland shipped the `xx-v4` draft in Jan 2025; wlroots 31 Mar 2025; Chromium 18 Aug 2025 ([Phoronix](https://www.phoronix.com/news/Chrome-Lands-Wayland-CM)); Qt Nov 2025 ([Phoronix](https://www.phoronix.com/news/Qt-color-management-v1)). In the interim Valve's `frog-color-management-v1` was the de-facto HDR path for games.

**IME (the fcitx5 problem).** Chromium defaults to `text-input-v1`; GNOME/Sway only serve v3; KWin serves v2 and v3 ([Arch wiki](https://wiki.archlinux.org/title/Fcitx5)). Result: Chrome/Electron on Mutter show no fcitx5 popup ([mutter #3200](https://gitlab.gnome.org/GNOME/mutter/-/issues/3200)); fcitx5's own wiki says to prefer v1 on KWin "due to a different understanding in text-input-v3 protocol" ([fcitx wiki](https://fcitx-im.org/wiki/Using_Fcitx_5_on_Wayland)); disabling v3 fixes IME but breaks AltGr ([Arch BBS](https://bbs.archlinux.org/viewtopic.php?id=305551)). Root cause: the IME is a third process bridged into the compositor via input-method protocols, and each client picks a protocol version.

**Clipboard managers** need a privileged protocol; `ext-data-control-v1` is still "testing" ([wayland.app](https://wayland.app/protocols/ext-data-control-v1)); Wine chose the wlr version because ext "is not yet widely supported" ([Wine MR 7336](https://gitlab.winehq.org/wine/wine/-/merge_requests/7336)).

**Window positioning.** Mir docs: "clients make requests and the server makes the final decisions" and "toolkit designers see it differently" ([Mir docs](https://canonical.com/mir/docs/stable/explanation/window-positions-under-wayland/)). Chrome tab tear-off needed `xdg-toplevel-drag` (merged 30 Jan 2024) ([Igalia](https://blogs.igalia.com/max/fallback-tab-dragging)). **Session restore**: `xdg-session-management` only merged in March 2026 ([It's FOSS](https://itsfoss.com/news/wayland-session-management/)).

**Fractional scaling / XWayland.** At scale 1.6, XWayland is "pixelated on HiDPI screens"; `xwayland:force_zero_scaling` fixes blur but then nothing is scaled ([Hyprland wiki](https://wiki.hypr.land/0.47.0/Configuring/XWayland/)).

**PipeWire.** Quantum tuning via `pw-metadata` is a recurring workaround for crackle ([EndeavourOS](https://forum.endeavouros.com/t/pipewire-guide-audio-crackling-popping-and-latency/69602)); PipeWire 1.6.0 shipped a Bluetooth codec ABI mismatch that broke A2DP ([CachyOS](https://discuss.cachyos.org/t/pipewire-1-6-0-update-breaks-bluetooth-audio-abi-mismatch-16-12/24296)).

**Takeaway**: almost every item is a consequence of (a) policy pushed to N independent compositors, (b) capabilities split across separate daemons (portal, PipeWire, IME, clipboard) joined by D-Bus. A single-vendor OS removes both.

---

## 2. Alternative architectures

**Arcan** (Björn Ståhl): "a display server built on the corpse of a game engine" ([Phoronix](https://www.phoronix.com/news/Arcan-Display-Server)), Lua-scripted policy. SHMIF is the local IPC, A12 is "the network equivalent of SHMIF" with zstd/BLAKE3/ChaCha, adaptive per-content compression ([Arcan wiki](https://github.com/letoram/arcan/wiki/Bill-of-Materials)). Key stance: "it is not even desirable for the underlying layers to be written so that they operate the same for local rendering as they would across a network"; demonstrates live migration of clients between display servers ([A12 post](https://arcan-fe.com/2020/10/28/a12-advancing-network-transparency-on-the-desktop/), [2023](https://arcan-fe.com/2023/11/18/a12)). Most directly relevant prior art for RDP/WebRTC work: build the remoting protocol as a first-class sibling of the local IPC, not as a screen-scraper.

**Fuchsia Scenic/Flatland**: a server-owned retained 2D scene graph. Clients build subgraphs; Scenic "may either send layers straight to the display or render them into a single layer with Vulkan"; updates are batched commands committed with `Present()` ([Flatland docs](https://fuchsia.dev/docs/concepts/ui/scenic/flatland)). View tree is recursive embedding ([RFC-0147](https://fuchsia.dev/docs/contribute/governance/rfcs/0147_view_system)). Frame scheduler: per-client queues, acquire fences, a "latch point" computed from requested presentation time and vsync ([frame scheduling](https://fuchsia.dev/docs/concepts/ui/scenic/frame_scheduling)). Text input is a system component (`text_manager`) that owns IME state ([text_manager.md](https://fuchsia.googlesource.com/fuchsia/+/main/src/ui/bin/text/docs/text_manager.md), [RFC-0096](https://fuchsia.dev/docs/contribute/governance/rfcs/0096_user_input_arch)). GPU: Magma splits a per-process client library from a system driver reached via IPC ([Magma](https://fuchsia.dev/fuchsia-src/development/graphics/magma)).

**Haiku app_server**: one server per session, ServerApp/ServerWindow threads per client window; the server draws "directly on the visible frame buffer" using clipping ([Haiku docs](https://haiku-os.org/documents/dev/windows_and_views_in_the_haiku_app_server)). Low latency, but a display-list-over-IPC model that scales poorly to GPU content.

**SerenityOS WindowServer**: Wayland-like shared bitmaps. **Redox Orbital**: `orbital:` scheme; GTK3 backend and fractional scaling landed mid-2026 ([Phoronix](https://phoronix.com/news/Redox-OS-June-2026)). **Essence**: kernel-resident window manager, custom UI lib, software vector renderer ([README](https://gitlab.com/nakst/essence)). **Plan 9**: `/dev/draw` via 9P ([draw(3)](https://plan9.io/sources/plan9/sys/man/3/draw)). **Mezzano**: single address space, no isolation, relies on Lisp safety — the closest existing analogue to "apps as wasm modules in one process" ([GitHub](https://github.com/froggey/Mezzano)).

**macOS**: Core Animation runs the layer tree in the render server with IOSurface as transport. **Windows DirectComposition**: `dcomp.dll` → `win32k.sys` → composition engine in `dwm.exe`; one engine composes all apps' visual trees ([MS docs](https://learn.microsoft.com/en-ie/Windows/Win32/directcomp/architecture-and-components)). **Android**: BufferQueue → SurfaceFlinger → HWC; vsync phase offset is the latency knob ([AOSP](https://source.android.com/devices/graphics/arch-sf-hwc)).

**Design axis: client buffers vs server scene graph**

| Criterion | Client-rendered buffers (Wayland, Serenity) | Server retained scene graph (Flatland, DComp, CA) |
|---|---|---|
| Latency | One extra copy/compose; client must predict deadline | Server owns timing; can animate/scroll without client wakeup |
| Remote display | Must encode full buffers (NVENC path) | Can ship scene-graph deltas, re-rasterize remotely (Arcan's thesis) |
| Mixed refresh | Client told per-surface refresh; still client-paced | Server re-samples each output independently |
| HDR | Per-surface colorspace negotiation protocol | Server knows every node's colorspace; one tone-mapping pass |
| Wasm-in-process | Pointless: buffer IPC between modules in one address space | Natural: toolkit writes directly into the graph |

Server-side scene graph wins on four of five axes. Keep an escape hatch: a "texture node" in the graph that accepts client-rendered GPU buffers (games, video, Chrome via compatibility layer).

---

## 3. GPU-side reality

**Native drivers**: Mesa Vulkan ICDs require a kernel DRM driver (NVK needs nouveau + GSP firmware, new ioctls and VM_BIND) ([Phoronix](https://www.phoronix.com/news/Nouveau-NVK-Linux-6.6-DRM-Next)). Writing a DRM-equivalent for NVIDIA from scratch is multi-year; Fuchsia solved it by requiring Vulkan-conformant UMA GPUs and running drivers in userspace.

**Software rendering at 3×4K**: one 4K RGBA8 frame is 33.2 MB. 120+60+60 Hz = 240 output frames/s → ~8 GB/s of final writes, realistically 16–25 GB/s of a ~50–90 GB/s DDR5 budget for composition alone. Evidence: Skia CPU full-screen 4K blits at 33–38 FPS ([Delphi Praxis](https://en.delphipraxis.net/tags/skia/)); llvmpipe <10 FPS at 1080p in games; tiny-skia 20–100% slower than Skia. `vello_cpu` is currently the most mature Vello variant, multithreaded + SIMD ([vello](https://github.com/linebender/vello)). Verdict: viable for bootstrapping/fallback with damage tracking, not steady state at 3×4K.

**Guest-GPU path (WSLg-style)**: Weston+FreeRDP; RAIL copies pixels, VAIL uses shared guest↔host memory; GPU-PV via `/dev/dxg` over VMBus ([MS blog](https://devblogs.microsoft.com/commandline/wslg-architecture), [DirectX blog](https://devblogs.microsoft.com/directx/directx-heart-linux/)). Inverse: run a Linux guest with the real DRM driver as a GPU server, the new OS as host or peer, sharing dma-buf-equivalent memory. The existing QEMU D-Bus display viewers are already this pattern.

**WebGPU as the single app API**: Dawn ships `webgpu.h` with Vulkan/D3D12/Metal backends ([Dawn](https://dawn.googlesource.com/dawn/+show/refs/heads/chromium/4573/README.md)); Zed dropped Blade for wgpu ([Zed commit](https://git.secluded.site/zed/commit/af8ea0d6c26192c45f44f473c0d4a7d6f72ed018)). **wasi-gfx** is WASI Phase 2, excludes windowing, lacks implementations before Phase 3 ([wasi-gfx](https://github.com/WebAssembly/wasi-gfx)). Treat the WIT as unstable; define own host imports and map later.

---

## 4. Toolkits, text, IME

- **Vello/Parley/Xilem**: `vello_cpu` + `vello_gpu` share "Sparse Strips" via `vello_common`; `vello_gpu` has WebGL2 and wgpu backends and no longer requires compute. Parley uses HarfRust, ICU4X, Fontique for fallback. All Rust, wasm-capable.
- **Blitz** (Dioxus): Stylo + Taffy + Parley + Vello, beta, renders Wikipedia-class no-JS pages ([Blitz](https://github.com/DioxusLabs/blitz)) — candidate for "HTML apps without Chromium".
- **GPUI**: everything reduces to "rectangles, shadows, text, icons, and images", one shader each ([Zed blog](https://zed.dev/blog/videogame)); now on wgpu.
- **Slint**: compiled markup, <300 KB runtime, WebGPU renderer experimental. **Makepad**: wasm/WebGL, Metal, DX11, OpenGL. **Iced**: wgpu. **egui**: no font fallback ([egui #5233](https://goodfirstissue.org/emilk/egui/issues/5233)), a hard blocker for CJK.
- **Flutter/Impeller**: default on Linux (Vulkan) as of 3.47 per third-party report.
- **cosmic-text** moved to HarfRust, swash, Chromium/Firefox-derived fallback lists; "choose font based on locale to work around unification" is still a roadmap item ([docs.rs](https://docs.rs/cosmic-text)) — pass `zh-Hans/ja/ko` locale per run into fallback.

**IME**: Copy Fuchsia — one system `text_manager` owning composition state, feeding commit/preedit to the focused view, with no client-chosen protocol version. Rime/libime engines can run as in-compositor modules.

---

## 5. Mixed refresh, VRR, tearing, 4K120

- `tearing-control-v1` supported in KWin 6.4, Hyprland 0.48, Sway 1.11, Mutter 48 ([wayland.app](https://wayland.app/protocols/tearing-control-v1)). KWin 6.7.0 three-monitor VRR crash fixed in 6.7.2 ([KDE bug 521909](https://bugs.kde.org/show_bug.cgi?id=521909)).
- wlroots removed backend vsync-waiting because it "introduces latency, especially when a client misses a frame" ("VRR is all about being able to present too-late frames earlier"). Sway exposes `max_render_time` per output ([sway(5)](https://man.archlinux.org/man/sway.5.en)).
- **KWin**: render-time prediction based on volatility, max two frames in flight ([KWin MR 4833](https://invent.kde.org/plasma/kwin/-/merge_requests/4833)); Plasma 6.7.3 popups locked to the 60 Hz secondary on a 165 Hz primary shows mixed-refresh is still fragile ([discuss.kde](https://discuss.kde.org/t/wayland-multi-hz-animation-fps-caps-applet-popups-locked-at-60hz-and-overview-triggers-system-wide-60fps-lock-plasma-6-7-3/48962)).
- **Hyprland 0.50**: `render:new_render_scheduling` (triple buffering only when falling behind), always explicit sync ([hypr.land](https://hypr.land/news/update50/)).
- **Fuchsia**: latch point per vsync, clients offset by half a vsync ([frame scheduling](https://fuchsia.dev/docs/concepts/ui/scenic/frame_scheduling)).
- **4K120 cabling**: HDMI Forum blocked AMD's open HDMI 2.1 ([Register](https://www.theregister.com/2024/03/02/hdmi_blocks_amd_foss/)); use DP 1.4 with DSC or DP→HDMI active adapters.

---

## Recommendations

1. **Server-owned retained scene graph (Flatland/DComp model), with texture nodes for GPU/video clients.** Wasm toolkits (Vello/Parley/Xilem, GPUI, Blitz) render straight into it; no buffer IPC between modules.
2. **Per-output render loops with KWin-style volatility-aware prediction and Hyprland-style conditional triple buffering**, VRR per output, tearing hint per node.
3. **Remote display as a scene-graph delta protocol (Arcan A12 pattern)** with video-encode fallback for texture nodes.
4. **System IME component (Fuchsia text_manager)** feeding the focused view; capture, clipboard, shortcuts, session restore are compositor services, not daemons.
5. **GPU bootstrap**: Linux guest as GPU server over shared memory (WSLg inverted) now; software `vello_cpu` fallback with damage tracking; native driver later. Expose WebGPU (`webgpu.h` semantics) as the single app API and track wasi-gfx without depending on it.
