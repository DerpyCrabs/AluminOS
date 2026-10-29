# 02 · Design direction for AluminOS

Synthesis of `01-machine-and-usage.md` and the four reports in `research/`. Written 2026-10-26, revised the same day after review; device ownership revised 2026-10-29 (§4, §5, §9: all hardware native, Linux VM is an escape hatch for proprietary software only).
Decisions taken by the owner: full OS from the start (no intermediate Linux-compositor stage); the RTX 4090 is driven by AluminOS natively; effort estimates in `research/` are read as agent-weeks, not person-years, with the caveats in §3.

## 1. Premise check (what the research changed)

**Privilege separation.** On the i7-13700K a syscall is ~100 ns and Spectre-class mitigations cost ~0 % (no KPTI on Raptor Lake). Removing the boundary buys no perceptible latency by itself. What it buys is zero-copy data flow and one component model instead of Wayland + D-Bus + PipeWire + portals. Keep the single address space; justify it by simplicity and zero-copy, not by syscall cost.

**Wasm as the universal app format.** 1.3–2.5× slower on compute in 2026 runtimes, 32-bit linear memory needed for the fast bounds-check path, no shared-everything threads, component model still Phase 1. That overhead dwarfs anything saved on syscalls. **Native Rust components in one address space are the primary app format.** Wasm is an optional format for third-party or rarely-rebuilt code and as a crash boundary.

**Linux VM for compatibility.** Correct and necessary for Chrome, Electron, Qt WebEngine, JVMs, Steam/Proton, CUDA. Porting those is not a speed question (they already run at native speed in the VM); porting is for UI integration. The VM is permanent for that class of software; native is for everything you touch all day.

## 2. Execution model: how apps stay as fast as Linux (or faster)

The question to answer: if the kernel and system services are one Rust image, how do *apps* get zero-copy I/O and cheap "syscalls" without becoming second-class?

**Apps are components in the same address space, same privilege level.** An app is a Rust crate compiled either into the system image (fused) or as a relocatable object loaded at runtime and linked against the kernel's exported symbol table. There is no app/kernel boundary to cross: a "syscall" is a direct or vtable call, < 5 cycles, inlinable under LTO when fused. RedLeaf measured 124 cycles for its *safest* cross-domain call (with unwind bookkeeping); a plain call is 25× cheaper than that and 300× cheaper than seL4 IPC.

**Zero copy is the default because there is nothing to copy across.**

| Path | Linux today | AluminOS |
|---|---|---|
| File read | `read()` copies page-cache → user buffer, or `mmap` + page faults | App receives `&[u8]` (or an owned `Buf`) pointing into the page cache. No copy, no fault. |
| Network receive | Copy from skb to user buffer, or io_uring with registered buffers | NIC DMA ring buffers are handed to the app by ownership transfer (RedLeaf `RRef` pattern). The app can own a queue pair outright (SPDK/DPDK-style) without any special "bypass" mode: bypass is the normal state. |
| Storage | `io_uring` / `O_DIRECT` for best case | App can own NVMe submission/completion queue pairs directly; the FS is a library. |
| GPU | Already usermode submission on NVIDIA; `ioctl` for allocation, VM_BIND, fences | Identical hardware mechanism (GPFIFO + doorbell), with allocation and VM_BIND as function calls into the in-image NVK/driver. App writes vertex/uniform data straight into GPU-mapped memory. |
| Display | App renders into a buffer, commits over Wayland, compositor samples it | For UI: app writes scene-graph nodes in place; the renderer reads them. No buffer at all. For games/video: the app's GPU texture is sampled directly by the renderer (same GPU memory, no handoff protocol). |
| Audio | PipeWire shared-memory rings via a daemon | App writes into the mixer's ring; the mixer is a crate. |
| IPC between apps | Pipes/sockets/D-Bus marshalling | Typed Rust interfaces; data passed by ownership transfer. |

So apps are **never slower than Linux**: each path above removes at least a syscall and often a copy. Apps compiled to wasm *are* slower (1.3–2.5×), which is why wasm is opt-in.

**Fusing.** A deployed system image is a whole-program build: kernel + drivers + services + the apps you keep resident, with LTO across all of them. Cross-component calls inline. For development, components load dynamically for hot-reload; RedLeaf's domain restart is the model.

**ABI.** Rust has no stable ABI, so the rule is: the world is rebuilt together, keyed by a build hash. Agents rebuild everything; this is a non-issue for a one-machine OS. Dynamically loaded components must match the hash or go through the wasm/stable-ABI path.

**Memory and faults.** Per-component heaps plus one exchange heap for transferred buffers (RedLeaf). A component panic unwinds to its boundary, frees its heap, and restarts; its outstanding exchange-heap objects are reclaimed. Rust's safety is the primary isolation; `unsafe` is confined to drivers and audited. For code you don't trust yet, an optional hardware "quarantine" (own page table, ring 3) exists at Linux-like cost (~100 ns per crossing), but it is a debugging tool, not the design.

**Threads and scheduling.** Apps are threads in one address space. Two run-queue pools (P and E cores via CPUID 0x1A); the focused view's threads and the renderer's frame deadline get the P-core pool; background work goes to E-cores. Frame deadlines per output (120/60/60 Hz) drive priority.

## 3. The RTX 4090 under AluminOS

Taken as a goal. What it concretely consists of, given GSP firmware does the heavy lifting on Ada:

1. **GSP boot.** Load the firmware image (nouveau uses `gsp-570.144`; the 615 driver ships a 27 MB `gsp_ga10x.bin`), run the booter/bootloader falcon sequence, set up the shared-memory RPC rings. The RPC message structures are published in `open-gpu-kernel-modules` (`src/common/sdk`, generated RPC headers) and are **version-locked to the firmware**: freeze on one firmware and never drift.
2. **RPC-driven object model.** Client/device/subdevice/channel allocation, memory objects, and events go through RM RPC. This is the "90 % in firmware" part: the kernel sends commands, firmware configures engines, clocks, power.
3. **GPU VM.** Page-table construction for GPU virtual memory (what NVK's `VM_BIND` needs). nouveau's `nvkm/subdev/mmu` is the reference.
4. **Channels and fences.** GPFIFO setup via RPC, doorbells, semaphore/interrupt plumbing for completion.
5. **Display.** Modesetting through the display engine (nouveau `dispnv50` + `nvkm/engine/disp`): three heads, DP 1.4 with DSC. HDMI 2.1 FRL is not implemented in nouveau; keep the 120 Hz panel on DisplayPort until it is.
6. **Userspace half = Mesa NVK, open source, C.** NVK has a winsys abstraction that "doesn't leak DRM or nouveau.ko details"; implement that winsys against the in-image driver and link Mesa NVK into the system image. Managarm compiled Mesa with few changes; its libc exposed Linux-isms, which is the easy route here too.

Estimated size: 15–25 K lines kernel-side (cut everything pre-Turing), plus the NVK winsys. That is weeks of agent output. **The bottleneck is not lines; it is the feedback loop.** There is no QEMU model of an AD102. Every mistake is a hard hang on the real machine. Mitigations that make this agent-tractable:

- **Use nouveau as the oracle.** On Linux, trace nouveau's GSP RPC traffic and MMIO sequence (kprobes/ftrace, or a patched nouveau that logs every RPC) for boot, modeset, channel alloc and a Vulkan triangle. AluminOS must reproduce the same sequence; diffs are concrete bugs. This turns driver bring-up into the kind of test-oracle problem agents solve well.
- **Second machine or second card for bring-up**, with serial console, PXE boot and a USB power switch, so an agent can iterate without touching your desktop.
- **Expect NVK-level performance**, ~50 % of the proprietary driver in games on Linux today, narrowing each Mesa release. For a 2D desktop at 3×4K that is ample. For games, see §5.
- **CUDA is closed userspace** and will never run outside Linux. Local CUDA needs the Linux VM with the GPU passed through, which conflicts with AluminOS owning it. Resolution: CUDA work goes to the DGX Sparks (already the case for inference), or a boot profile hands the 4090 to the Linux VM for a session.

The agent-weeks framing is accepted for writing code. The open risks that agents do not compress are the version-locked firmware ABI, the lack of an emulator, and FRL on HDMI.

## 4. Architecture

```
┌────────────────────────────────────────────────────────────────────────────┐
│ AluminOS system image  (Rust, one address space, ring 0, LTO-fused)        │
│                                                                            │
│  boot (Limine) · uACPI · PCIe/MSI-X · NVMe · xHCI · USB HID · UAC2 · igc   │
│  GPU: GSP driver + Mesa NVK (linked in)                                    │
│  renderer: wgpu/Vulkan on NVK, per-output loop, HDR once, KMS scan-out     │
│  scene graph (retained) · input router · IME (system component) ·          │
│  clipboard · capture = read the graph · shortcuts · session restore        │
│  mixer · FS · net stack                                                    │
│  native apps (Rust components) · wasm components (optional)                │
│  hypervisor (VMX/EPT) ──► Linux VM                                         │
└──────────────────────────────┬─────────────────────────────────────────────┘
                               │ virtio-blk/net/fs/input/snd, vsock
                               │ virtio-gpu with Venus (AluminOS hosts virglrenderer on NVK)
┌──────────────────────────────┴─────────────────────────────────────────────┐
│ Linux VM: Chrome, Electron, Steam/Proton, mpv, JVMs, Bun, CUDA(if passed)  │
│  Wayland shim exports each toplevel as a texture node; receives routed     │
│  input, IME commits, clipboard. Only virtio devices by default; no VFIO.   │
│  Nothing of the portal/PipeWire zoo leaks out.                             │
└────────────────────────────────────────────────────────────────────────────┘
```

Why the compositor is a server-side retained scene graph rather than client buffers: wins on remote display (ship node deltas, encode only texture nodes), mixed refresh (server re-samples per output), HDR (one tone-map pass), and in-process toolkits (write nodes, no buffer IPC). Texture nodes cover games, video, and Linux windows. Capture, recording, automation and accessibility are reads of the graph. IME is one system component feeding the focused view, which removes the text-input-v1/v3 class of bugs structurally. Remote display is the same protocol with a renderer on the far side (what `hypr2web` approximates today with a screen scrape).

## 5. Linux VM and the GPU

AluminOS owns the 4090. Linux apps get GPU through virtio-gpu with Venus: AluminOS links virglrenderer (C) and backs it with NVK. Chrome OS runs Steam this way; measured Venus performance is ~63 % of native in one Proxmox test and "near native" per Google. For full-speed games or CUDA, a boot profile instead passes the 4090 through to the VM and AluminOS falls back to a non-accelerated console (UEFI GOP framebuffer, or the iGPU once enabled in BIOS and given a modesetting driver). Both profiles share one system image.

Devices (revised 2026-10-29 by the owner): every device on the machine is driven natively by AluminOS, including NVMe, igc, both xHCI controllers, CNVi Wi-Fi, Bluetooth, Thunderbolt and HDA. Native drivers for Wi-Fi, BT, TB and HDA come later than NVMe, xHCI and igc, but they are AluminOS work, not Linux work. The Linux VM is an escape hatch for proprietary software only; by default it sees virtio devices and nothing else. VFIO passthrough is an optional per-session profile for software that needs a real device (CUDA on the 4090), never the standing home of any device. Prerequisite for that optional profile: `intel_iommu=on iommu=pt` and recorded IOMMU groups. Hypervisor: own VMX/EPT, 8–15 K lines to boot Linux with virtio; VFIO-grade passthrough roughly doubles that (DMAR, interrupt remapping, resizable-BAR and reset quirks on the 4090).

## 6. Kernel decisions

| Decision | Choice | Reason |
|---|---|---|
| Language | Rust, `#![no_std]`, components are crates | Theseus/RedLeaf precedent; agents write Rust well; `unsafe` auditable |
| Privilege | Single address space, ring 0, one page table (guard pages, huge pages, EPT only) | §1 and §2 |
| Fault isolation | Ownership + unwinding + component restart; optional MMU quarantine for untrusted code | Recovery over prevention |
| App format | Native components, fused or hot-loaded; wasm opt-in (32-bit memory, guard pages) | §2 |
| System ABI | Interfaces defined once (Rust traits / WIT), bound natively and to wasm | One definition, two bindings |
| Scheduling | P/E pools, focused view + renderer deadline on P | Linux ignores HFI too |
| Linux ABI | Not a goal; compatibility is the VM | ABI emulation is where OSes die (WSL1, Linuxulator) |
| Filesystem | Own FS on a dedicated partition; user data stays on btrfs/NTFS inside the Linux VM via virtio-fs until an own FS is trusted | Don't rewrite btrfs first |
| Boot/ACPI | Limine, uACPI, MSI-X everywhere, MCFG/MADT/FADT only | Weekend items |
| Test oracle | QEMU `isa-debug-exit` harness, record/replay, snapshot tests, nouveau-trace oracle for GPU, second physical box as CI runner | Every AI-built OS stalled where tests stopped |

## 7. Native app stack

Your apps are TypeScript (Effect, EffectWeb, Bun) with Rust backends.

1. **EffectWeb gets a scene-graph backend** so your apps' UI is native AluminOS UI while their logic runs wherever a JS engine exists (Bun in the VM first; a native JS engine component later).
2. **Rust system UI on Vello/Parley** (shell, terminal, settings, files). Parley has HarfRust shaping and locale-aware fallback; pass `zh-Hans/ja/ko` per run. Not egui (no CJK fallback).
3. **Blitz** (Stylo + Taffy + Parley + Vello) for HTML documents without JavaScript.

WebGPU (`webgpu.h` via wgpu on NVK) is the single graphics API for native apps.

## 8. Order of work

1. Test rig first: QEMU harness with exit codes, serial, record/replay; a second physical box with serial + PXE + USB power switch.
2. Kernel core in QEMU: Limine, uACPI, SMP, paging, heap, scheduler, components + unwinding, virtio drivers.
3. Bare metal on the second box: NVMe, xHCI, HID, igc. Each is QEMU-testable first.
4. GPU bring-up on the second box against the nouveau trace oracle: GSP boot → modeset one head → channel + fence → NVK triangle → three heads at 120/60/60.
5. Scene graph + renderer + input + IME; the shell.
6. Hypervisor + Linux VM + virtio + Venus; Wayland shim. Native Wi-Fi, BT, Thunderbolt and HDA drivers follow as their own steps; no device is assigned to the VM.
7. Move to the main machine when steps 4–6 survive a week on the second box.

Spec to write next: `03-scene-graph-protocol.md` (node types, deltas, frame pacing per output, input routing, IME, clipboard) and `04-component-model.md` (component boundary, exchange heap, unwinding, hot reload, build hash).

## 9. What stays in Linux, said plainly

Only proprietary or unportable software: the Chromium/Electron/Steam/CUDA class. Their windows are first-class AluminOS views; their processes don't move. No hardware stays in Linux. Wi-Fi, Bluetooth, Thunderbolt and HDA are later native drivers, not Linux responsibilities (owner revision 2026-10-29; earlier text that assigned them to the VM via VFIO was wrong).
