# AluminOS

**AluminOS** is a native Rust **single-address-space operating system (SASOS)**
built for modern desktop hardware. Kernel, drivers, filesystems, GPU stack,
compositor, web engine and applications all run inside one shared address space
(`shared-CR3` on `x86_64`, `EL1` on `aarch64`) at one privilege level, replacing
traditional syscall traps, context switches and multi-daemon IPC with direct
typed function calls and ownership transfer.

---

## How AluminOS differs from Linux and Windows

| Dimension | Linux / Windows | AluminOS |
| --- | --- | --- |
| **Address space & privilege** | Per-process page tables, ring 3 → ring 0 syscall transitions, CR3 switches and TLB churn | **Shared-CR3 SASOS** in one privilege level: no syscall trap, no user/kernel copy, no process address-space switch |
| **System calls & sync** | Kernel traps (`syscall`), `futex`/`wineserver` IPC, multi-layer marshalling | Direct in-process calls, lock-free per-object Events/Semaphores, per-CPU heaps and 64-shard page/dentry cache |
| **Display & desktop stack** | Wayland/X11 + DRM/KMS + D-Bus + PipeWire + portals + per-client buffers | Single in-process retained scene graph with 2D damage tracking, occlusion culling, native IME/clipboard, direct Vulkan scanout and async display flips |
| **Windows compatibility** | Wine/Proton multi-process architecture with `wineserver` IPC and Linux syscall translation | **Flat-Space Win64 personality**: direct PE64/DLL loader and SASOS multi-process core calling native sync, memory, ext4 and Vulkan directly |
| **Drivers & storage** | Monolithic C kernel modules (`i915`/`xe`, `nouveau`, `ext4`, `iwlwifi`) | **Native Rust drivers & services**: Intel ANV/GuC + Display 14, NVIDIA NVK/GSP, NVMe, ext4+JBD2, USB xHCI, Intel Wi-Fi (`iwlwifi`), HDA/USB audio mixer, TLS 1.2/1.3 |
| **Image model** | Separate kernel, initramfs, dynamic userland and distro packages | One complete OS image per architecture (`x86_64` and `aarch64`); hardware drivers and apps activate at runtime |

---

## Real-world workloads & measured results

All bare-metal `x86_64` measurements below were captured on a **Khadas Mind**
(**Intel Core Ultra 7 255H**, **Arc 140T iGPU**, 28W Psys PL1 / 60W package PL1)
running AluminOS from NVMe ext4, compared on the same hardware against Linux
(`CachyOS` / Linux 7.3 + Wine/ANV):

### Gaming & 3D graphics (bare-metal Intel Core Ultra 7 255H / Arc 140T)

- **Cyberpunk 2077 (720p Custom, FSR2 Auto, RT off, 28W Psys, identical `UserSettings.json`)**:
  - **AluminOS**: **44.29 avg** / 32.44 min / 57.31 max FPS (2,845 frames in 64 s, 105.6 s full warm run, `e2fsck` clean) — **2.39× (+138.9%) faster than Linux**
  - **Linux (Wine + ANV)**: **18.54 avg** / 13.62 min / 23.03 max FPS (~1,190 frames)
- **Win64 microbenchmarks & graphics APIs (same silicon vs Linux 7.3 + Wine 11.21)**:
  - `ntsync_bench.exe`: **3.44M ops/s** (14.5 ms) vs Linux 347k ops/s (144 ms) — **9.9× faster**
  - `vk_triangle.exe` (Vulkan): **1,607–1,646 FPS** (0.234 s wall vs Linux 7.40 s)
  - `d3d12_triangle.exe` (vkd3d-proton): **811 FPS** (0.973 s wall vs Linux 1.43 s)
  - `d3d11_triangle.exe` (DXVK): **638 FPS** (0.615 s wall vs Linux 1.38 s)
- **vkQuake (`demo1`, 1920×1280, vsync off)**: **258–283 FPS** bare-metal Intel
  HDMI (301–324 FPS in Intel VFIO vs 201–307 FPS Linux; **620.7 FPS** on
  NVIDIA RTX A2000 VFIO).

### Real Windows applications (Flat-Space Win64 personality)

- **Firefox (Win64 `firefox.exe`) — Speedometer 3.0**: **22.2 ± 1.5** across a
  full 10-iteration bare-metal run, exercising on-demand 2 MiB→4 KiB huge-page
  demotion, scoped `INVLPG` shootdowns, GDI32 2D, WASAPI/waveOut audio,
  Winsock2 and Registry.
- **Geekbench 7.1.0** — native PE64 execution with XSAVE/AVX2, 2 MiB huge pages,
  and native WinHTTP HTTPS bridge (**2,707 Single-Core / 10,542 Multi-Core** on
  bare-metal Mind vs **2,812 SC / 10,837 MC** native Linux under identical cooling).
- **ripgrep (`rg.exe -j 14`, 41 MiB corpus)** — **~17–22 ms** warm search over native ext4.
- **SQLite (`sqlite3.exe`, 300K rows + index + `integrity_check`)** — **~730 ms** on native ext4 disk with full JBD2 journaling.
- **PostgreSQL 17.4 (`postgres.exe`, 200K rows + 49 MB WAL + 30 fsyncs)** — **~1.88 s** end-to-end database run on native ext4 + Winsock2 + SASOS multi-process core.

### Native ext4 + JBD2 reliability

- Full native Rust **ext4** with **JBD2** journaling (`data=journal` and
  `data=ordered` up to 4 MiB) in [services/ext4](services/ext4).
- Verified by **218+ recovery and power-cut tests** checked with `e2fsck -fn`
  and **98,000+ Linux 7.3.1 interop checks**, backed by a unified 64-shard
  clean-read + write-back page/dentry/stat/dir cache.

---

## System architecture at a glance

- **Kernel & Memory (`kernel/`, `arch/`, `board/`)**: Shared-CR3 SMP kernel on
  `x86_64` and `aarch64` with 2 MiB huge pages, atomic 2 MiB→4 KiB block
  demotion, scoped `INVLPG` TLB shootdowns, dynamic `TableStore` growth,
  per-CPU lock-free slab heaps, XSAVE/AVX2, `swapgs` kernel-GS / Win64 TEB
  separation, hybrid P/E/LP-E HWP power tuning and ACPI MWAIT C-states.
- **Graphics, Display & Audio (`drivers/display/`, `drivers/hda/`, `drivers/usb/`, `ui/`)**:
  Mesa 27 Vulkan & Vulkan Video through **ANV** (Intel Core Ultra 7 255H, GuC
  submission, Display 14 HDMI + hardware scaling, VCS0 hardware video) and
  **NVK** (NVIDIA RTX A2000, GSP firmware), plus VirtIO-GPU 2D scanout on
  `aarch64`. Retained scene graph (`ui/scene`, `ui/desktop`) with 2D damage
  regions, occlusion culling, async primary flips and native HDA/USB audio mixer.
- **Native Browser — DerpBird (`apps/derpbird/`, `personality/derpbird-webui/`)**:
  Embedded Ladybird/LibWeb engine (`032f4b1c8cc`) compiled directly into the
  OS image with Vulkan/Skia GPU compositing, native WebUI, native TCP/IP +
  TLS 1.2/1.3 + HTTP/HTTPS stack (`services/network`, `services/tls`,
  `services/http`), WebSockets and native audio.
- **Flat-Space Win64 Personality (`personality/win64/`, `kernel/src/win64_*.rs`)**:
  PE64/DLL loader with API-Set routing and x64 SEH/C++ unwinding, SASOS
  multi-process core, Direct3D 11/12 via DXVK and vkd3d-proton, WASAPI/waveOut,
  GDI32, Winsock2, WinHTTP and Registry.
- **Native Hardware & Hypervisor (`drivers/`, `firmware/`, `services/hypervisor/`)**:
  NVMe, USB xHCI (HID, BOT/UAS storage, CDC/RNDIS Ethernet, UAC1 audio, nested
  hubs), Intel AX211 CNVi Wi-Fi (`iwlwifi`), VirtIO, uACPI, and an in-kernel
  VMX/EPT hypervisor capable of booting stock Linux guests cleanly.

---

## Development & documentation

Source editing happens locally; builds, host tests, VMs and bare-metal trials
run on **Mind** (`x86_64`) and **`spark-3`** (`aarch64`) via
`scripts/remote.sh`, `scripts/mind_verify.py` and `python3 -B scripts/arch-check.py`.
See [AGENTS.md](AGENTS.md) for full workflow and verification rules.

- [Architecture overview](ARCHITECTURE.md)
- [Active goals](GOAL.md) · [Roadmap](ROADMAP.md) · [Bootstrap hack ledger](HACKS.md)
- [Runner setup (`mind` and `spark-3`)](docs/07-spark-runners.md) · [Physical boot on Khadas Mind](docs/physical-boot.md)
- [Intel iGPU qualification](docs/intel-igpu-qualification.md) · [NVIDIA RTX A2000 VFIO guide](docs/vfio-a2000.md)
- [Hardware portability](docs/06-test-platform-and-hardware-portability.md) · [Early Ethernet & USB boot](docs/early-ethernet.md)
- [NVMe](docs/nvme-development.md) · [USB subsystem](docs/usb-development.md) · [USB input](docs/usb-input.md)
- [Design background](docs/02-design-direction.md) · [Porting layers](docs/05-porting-layers.md) · [Artifacts policy](docs/repository-artifacts.md)
- [Current C++ engine recipe](toolchains/cxx/current/README.md) · Architecture Decision Records in `adr/`
