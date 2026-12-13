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

Ordinary Win64 processes share the system address space. On x86-64, trusted
PE code runs at CPL1 with IOPL 0 so arithmetic sequences using POPFQ cannot
disable preemption. The ABI bridge enters CPL0 without switching CR3. These
levels still share supervisor pages and provide no memory isolation.

A restricted primary
token requires the x86 VMX/EPT path. The loader reserves a range in the same
virtual address allocator and admits only private PE images, private stacks,
TLS and supported host calls. Missing gates, handle inheritance and unsupported
processor features fail admission. The Win32 access checks alone provide no
memory isolation in the shared address space.

#### Auditing Win64 imports

`cargo win64-audit` compares ordinary and delay imports of x64 PE files with
the same export tables the loader uses. Pass a file or a directory tree.
Optionally add the Win32 projection from Microsoft's
[windows-rs](https://github.com/microsoft/windows-rs) and one or more
`--log` inputs from guest tracing.

```sh
mkdir -p target
cargo +nightly-2026-10-26 win64-audit \
  --sdk ~/.cargo/registry/src/*/windows-sys-0.61.2/src/Windows/Win32 \
  --log path/to/serial.log path/to/application >target/win64-audit.json
```

`registered` means the loader found an entry point. Check its behavior
separately. `fixed` identifies explicit constant responses, `unavailable`
identifies unsupported services and `missing` means no known provider.
`pe-candidate` identifies an export in the scanned files without testing DLL
search order. `sdk_modules` groups bindings by namespace. Check `skipped`,
dynamic lookup misses, `observed_fixed_calls` and per-symbol `observed_errors`
before prioritizing implementations. A trace only covers the paths exercised.

A `driver` binding depends on the active graphics provider. A software display
returns `DXGI_ERROR_UNSUPPORTED` for factory and device creation. The
`isolated_gate` field indicates whether a restricted child can call a particular
import. One supported import does not establish that the whole image can run.

#### Interactive VM verification

Build once with `scripts/remote.sh build --machine thinkpad`. For an offline
desktop with temporary disk changes and the physical Intel GPU, use

```sh
ALUMINOS_VM_INTERACTIVE=offline ALUMINOS_VM_MEMORY_MIB=24576 \
  scripts/remote.sh run --machine thinkpad --gpu intel --case browser \
  --journal-peer 127.0.0.1:48163 --timeout 180
```

Intel passthrough stops the Linux display manager for the session. Close or
save host applications first. The runner restores the driver and verifies
Vulkan readback afterwards. Use `--gpu virtio` to leave the host display
alone. Offline mode restricts the network to the forwarded control port,
checks the filesystem after shutdown and discards the transaction from the
publication path. Mode `1` uses normal networking and publishes successful runs.

Run the following on the runner from its build directory, with `run` set to
the printed invocation directory. Intel runs require root access to the private
directory. The key is removed at shutdown. Use an installed PE test binary.

```sh
vmctl() {
  python3 -B scripts/remote_control.py --key "$run/esp/journal-key" 127.0.0.1:48163 "$@"
}
vmctl trace-waits
vmctl launch win64 -- /native/win64/gdi_input.exe
vmctl status
vmctl screenshot --out "$run/desktop.png"
```

Click the orange area, verify the green frame and send `vmctl keypress --chord tab`.
Check for `WIN64 gdi_input PASS` and zero workers. Use `vmctl stop-win64` to
stop a running application and `vmctl reboot` to finish the VM validation.
Check the runner report for shutdown, root verification and GPU retirement.

If guest control stops responding, run `touch "$run/request-backtrace"` on
the host with more than 15 seconds left in the VM session. The runner briefly
pauses the guest for a local GDB snapshot of all virtual CPUs, detaches and
writes `cpu-stacks-*.txt` in the same directory. This requires GDB on the runner.

## Verification & runners

Builds, executable host tests, VM runs and bare-metal Mind trials run through
`scripts/remote.sh` and `scripts/mind_verify.py` on **Mind** (`x86_64`) and
**`spark-3`** (`aarch64`). See [AGENTS.md](AGENTS.md),
[docs/07-spark-runners.md](docs/07-spark-runners.md), and
[docs/physical-boot.md](docs/physical-boot.md). Detailed design rationale lives
in `adr/` and [docs/02-design-direction.md](docs/02-design-direction.md).
