# AluminOS architecture

AluminOS is a native Rust single-address-space desktop operating system (SASOS).
The kernel, device drivers, filesystems, Mesa 27 Vulkan drivers, Skia
compositor, DerpBird browser and Win64 personality execute in one shared address
space (`shared-CR3` on `x86_64`, `EL1` on `aarch64`). Each architecture builds
one complete kernel image; hardware drivers and applications are selected at
runtime.

## Architectural boundaries

Layering and unsafe-code budgets are enforced locally by
`python3 -B scripts/arch-check.py` against `arch/layers.toml`,
`unsafe_budget.toml`, and [HACKS.md](HACKS.md).

- **`arch/` and `board/`**: CPU ABI, interrupts, page-table formats, cache
  maintenance, timers, XSAVE/AVX2, `swapgs`, HWP/MWAIT power management, and
  machine/firmware topology (`x86_64` and `aarch64`). Shared services must not
  gate on architecture or machine names.
- **`kernel/`, `kernel/memory/`, `kernel/scheduler/`, `kernel/platform/`**:
  Core runtime, owned frame/table/mapping allocators, preemptive SMP scheduler,
  device owners and personality integration.
- **`drivers/` and `firmware/acpi/`**: Native PCI, NVMe, block cache, VirtIO,
  Intel ANV/GuC/Display 14 and NVIDIA NVK/GSP drivers, HDA/USB audio, xHCI USB
  (HID, BOT/UAS storage, CDC/RNDIS network, UAC1 audio, hubs), Intel Wi-Fi
  (`iwlwifi`), serial and uACPI.
- **`services/`**: Native ext4+JBD2 (`services/ext4`), VFS (`services/filesystem`),
  network (`services/network`), TLS 1.2/1.3 (`services/tls`), HTTP/HTTPS
  (`services/http`), executor (`services/executor`), system input/IME
  (`services/interaction`) and VMX/EPT hypervisor (`services/hypervisor`).
- **`ui/` and `apps/`**: Retained scene graph (`ui/scene`), desktop window
  manager (`ui/desktop`), text/font rendering (`ui/text`, `ui/font`), DerpBird
  controller (`apps/derpbird`) and camera app (`apps/camera`).
- **`personality/`**: Flat-Space Win64 (`personality/win64`), POSIX/mlibc
  runtime (`personality/libc`), DerpBird WebUI (`personality/derpbird-webui`),
  SDL3 and browser runtime bridges.

## Core subsystems

### Memory & SMP

- **Owned virtual memory (VM v2)**: 2 MiB huge pages across PE images and large
  allocations with atomic on-demand 2 MiB → 512×4 KiB block demotion for
  sub-page `VirtualProtect`/`VirtualFree` transitions.
- **Targeted TLB invalidation**: Scoped local `INVLPG` ranges and masked remote
  shootdowns (`Shootdown::flush_masked`) tracking active Win64 CPUs so live
  `RW↔RX` transitions avoid global broadcast flushes.
- **Dynamic scaling**: Multi-extent `TableStore` growth from physical frames on
  both architectures, per-CPU lock-free slab heaps, and generation-scoped
  least-loaded L3/LRU worker placement across hybrid P/E/LP-E topologies.
- **x86_64 execution state**: XSAVE/AVX2 enabled on BSP and APs; `swapgs`
  separates kernel `GS_BASE` from user/Win64 TEB `GS_BASE`.

### Storage & native ext4

- **Native ext4 + JBD2 (`services/ext4`)**: Full journaling supporting both
  `data=journal` and `data=ordered` (up to 4 MiB writes), verified by 218+
  recovery/power-cut tests (`e2fsck -fn`) and 98k Linux 7.3.1 interop checks.
- **Unified cache**: 64-shard clean-read + write-back page, dentry, stat and
  directory cache shared across native services and Win64 file I/O.
- **Persistent root**: Each deployment owns one persistent ext4 root selected
  by `system-root.json`; VM runs operate on transaction copies and publish only
  after host validation and clean shutdown.

### Graphics, display & audio

- **Intel Core Ultra 7 255H (`x86_64`)**: Native GuC submission, streaming RCS
  queue with HWSP completions, 2 MiB PPGTT collapsing, Mesa 27 ANV, Display 14
  HDMI scanout with hardware scaling and async flips, and VCS0 Vulkan Video.
- **NVIDIA RTX A2000 (`x86_64` VFIO)**: Native GSP firmware driver, GPU VM,
  display engine and Mesa 27 NVK + Vulkan Video.
- **`aarch64` (`spark-3`)**: KVM execution with CPU/Skia rendering and
  VirtIO-GPU 2D scanout.
- **Compositor & audio**: Retained scene graph with 2D `DamageRegion`
  propagation and front-to-back occlusion culling; unified native HDA and USB
  audio mixer.

### Browser (DerpBird) & POSIX personality

DerpBird (`032f4b1c8cc`) replaces earlier Ladybird builds as the embedded web
engine. Its C++ engine archives link directly into the OS image via
`personality/libc` (mlibc), rendering through Vulkan/Skia and talking to the
native Rust controller (`apps/derpbird`), WebUI (`personality/derpbird-webui`),
and native network/TLS/HTTP services via owned in-process calls without sockets
or sidecar processes.

### Flat-Space Win64 personality

`personality/win64` and `kernel/src/win64_*.rs` load unmodified 64-bit Windows
PE/DLL binaries directly into the shared address space:

- **No `wineserver` IPC**: Handles, Events, Semaphores, Mutexes, Condition
  Variables, `WaitOnAddress`, SRWLocks, IOCP and pipes run in-process with
  lock-free fast paths.
- **SASOS multi-process core**: Process/thread/TEB/PEB lifecycle, x64 SEH/C++
  unwinding, TLS/FLS, API-Set routing, Registry, Winsock2, WinHTTP, GDI32 2D,
  and WASAPI/waveOut audio.
- **Graphics**: Direct Vulkan thunking into native ANV/NVK supporting DXVK
  (D3D11) and vkd3d-proton (D3D12), running real games and applications
  including Cyberpunk 2077, Geekbench 7.1.0, ripgrep, SQLite, PostgreSQL 17.4
  and Firefox.

## Verification & runners

Builds, executable host tests, VM runs and bare-metal Mind trials run through
`scripts/remote.sh` and `scripts/mind_verify.py` on **Mind** (`x86_64`) and
**`spark-3`** (`aarch64`). See [AGENTS.md](AGENTS.md),
[docs/07-spark-runners.md](docs/07-spark-runners.md), and
[docs/physical-boot.md](docs/physical-boot.md). Detailed design rationale lives
in `adr/` and [docs/02-design-direction.md](docs/02-design-direction.md).
