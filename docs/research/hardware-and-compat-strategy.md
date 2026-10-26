# Research · Hardware & compatibility strategy for Z790 PG-ITX/TB4 + RTX 4090 (agent report, 2026-10-26)

Besides web sources, the agent measured the actual target machine with `lspci`, `/sys`, `/proc/config.gz`, and the installed `/usr/src/nvidia-615.78.08` tree. Those numbers are marked **[measured]**.

## 0. Ground truth from the machine [measured]

- PCI topology: 4090 (`01:00.0/.1`) on CPU PEG `00:01.0` (PCIe 5.0 x16 port, card is 4.0); 9100 PRO on CPU port `00:06.0`; 990 PRO on PCH root `00:1a.0`; Maple Ridge TB4 (`8086:1136/1137/1138`) behind PCH root `00:1b.0`; Killer E3100X (`8086:3101`, igc) behind `00:1c.0`; 970 EVO Plus behind `00:1d.0`. CNVi Wi-Fi is `00:14.3`, a function of the same multifunction device as the only xHCI (`00:14.0`). HDA is `00:1f.3`, alongside eSPI/SMBus/SPI.
- IOMMU: 0 groups. The omarchy kernel has `CONFIG_INTEL_IOMMU=y` but not `INTEL_IOMMU_DEFAULT_ON`, and the cmdline lacks `intel_iommu=on`. The ACPI `DMAR` table *is* present, so VT-d is enabled in BIOS; adding `intel_iommu=on` (plus `iommu=pt`) is all that is needed. Kernel has `VFIO_PCI=m`, `VFIO_PCI_DMABUF=y`, `KVM=m`. CPU exposes `vmx`, `ept`, `vpid`, `x2apic`, `tsc_deadline_timer`.
- Thunderbolt: `security = none`, `iommu_dma_protection = 0` — all PCIe tunnels auto-authorized.
- iGPU: no `00:02.0` device — UHD 770 is **disabled in BIOS**. The board exposes 1x HDMI 2.1 (TMDS, 4K60 max) + 1x DP 1.4 w/ DSC + DP-alt over the two USB4 ports for the iGPU ([ASRock spec](https://pg.asrock.com/MB/Intel/Z790%20PG-ITXTB4/index.asp)).
- Firmware sizes: Ada GSP `gsp_ga10x.bin` = 27 MB (615.78.08); nouveau uses `ga102/gsp/gsp-570.144.bin`; AX211 ucode 1.68 MB.

## 1. The RTX 4090 — the real blocker

### (a) Port NVIDIA open-gpu-kernel-modules (Open RM)

OS-agnostic Resource Manager under `src/`, Linux "kernel interface layer" under `kernel-open/` ([README](https://github.com/NVIDIA/open-gpu-kernel-modules)). Installed 615.78.08 tree **[measured]**:

| Component | Lines |
|---|---|
| `src/nvidia` (RM core) | 1,583,608 (905K generated) |
| `src/common` | 460,954 |
| `src/nvidia-modeset` (NVKMS) | 106,232 |
| `src/nvidia/arch/nvalloc/unix` (Unix glue in nvidia.ko) | 54,184 |
| `kernel-open/nvidia` (Linux glue) | 51,241 (~35K without nvswitch/libspdm) |
| `kernel-open/nvidia-modeset` glue | 2,617 |
| `kernel-open/nvidia-drm` (Linux-only) | 18,136 |
| `kernel-open/nvidia-uvm` (CUDA UVM, Linux-only) | 154,127 |

Contract: `os-interface.h` declares **~160 `os_*` functions** the RM calls; `nv.h` declares ~278 `rm_*` entry points. Port surface for nvidia.ko: **15–30K lines of new OS code**, needing MMIO/WC mappings, contiguous and scatter DMA with IOMMU-aware map/unmap, MSI-X (many vectors), threads/workqueues, and a user ioctl/mmap path. NVIDIA ships the FreeBSD driver with a source BSD glue around the same RM ([FreeBSD README 610.x](https://download.nvidia.com/XFree86/FreeBSD-x86_64/610.43.03/README/)); FreeBSD also builds `nvidia-drm-kmod` via LinuxKPI ([OSNews](https://www.osnews.com/story/136738/freebsd-experimenting-with-a-port-of-nvidias-linux-open-drm-kernel-driver/)). So "Open RM on a non-Linux kernel" has precedent — by NVIDIA.

The killer is **userspace**: the RM ioctl ABI is consumed only by NVIDIA's closed `libnvidia-glcore`, `libnvidia-eglcore`, `libcuda`, `libnvidia-vulkan-producer`, plus `nvidia-drm` + libdrm for KMS. Closed userspace is Linux-ELF, uses glibc, `/dev/nvidia*`, `/proc/driver/nvidia`, libdrm. You end up re-implementing a Linux syscall personality to host it. **1–2 person-years to lights-on-with-KMS**, then locked to an unsupported ABI.

### (b) nouveau/NVK + GSP, or Nova

NVK on Ada: kernel loads 570.144 GSP firmware, RPC to it (nvkm `subdev/gsp`), exposes nouveau uAPI: `GEM_NEW/INFO/CPU_PREP`, `CHANNEL_ALLOC`, `NVIF` object ioctl, `VM_INIT/VM_BIND/EXEC` + syncobj (6.6) ([LKML](https://lkml.iu.edu/hypermail/linux/kernel/2308.0/06228.html), [LPC GSP VA](https://lpc.events/event/17/contributions/1505/attachments/1315/2641/Nouveau%20GSP%20GPU%20VA%20management.pdf)). Mesa's NVK has a winsys abstraction that "doesn't leak DRM or nouveau.ko details" ([Phoronix](https://www.phoronix.com/news/NVK-Platform-Abstraction)) — a gift for a hobby OS: implement the NVK winsys for your own kernel.

Kernel-side to write/port (nouveau is 6.9 MB / 1,308 files): GSP boot (booter/bootloader/scrubber falcons, RM-RPC ring with version-locked structs), GPUVA page tables, channel/fence, display (`dispnv50` 386 KiB + `nvkm/engine/disp` 317 KiB). **~15–25K lines minimum** cutting pre-Turing; GSP RPC ABI must match firmware exactly.

Performance: Phoronix (Linux 6.18 + Mesa 26.0-dev) measured RTX 40/50 on nouveau+NVK at **~50% of NVIDIA 580 geomean, ~40% at 4K GravityMark** ([review](https://www.phoronix.com/review/nvidia-nvk-linux-618-mesa-26/10)); Mesa 26.2 narrowed some titles. No HDMI 2.1 FRL in nouveau: HDMI = TMDS = 4K60. **The 120 Hz panel must stay on DP** (Open RM does FRL).

Nova (Rust): as of LPC 2026 GSP boots on Turing–Blackwell, "basic functionality coming online," not end-user ready, no timeline; nova-drm in mainline is a 6-file stub, nova-core ~613 KiB ([Phoronix LPC 2026](https://www.phoronix.com/news/Nova-Driver-LPC-2026)). **Nothing to port in 2026.**

### (c) Invert: minimal Linux owns the GPU, new OS is a guest

The only path where the 4090 runs at 100% with 4K120 FRL and three heads. Host = tiny Linux (kernel + crosvm + nvidia-open + minimal compositor or bare DRM/KMS), guest = your OS with virtio-gpu. Guest GPU options: 2D virtio-gpu scanout (~2–3K lines), **Venus** (your OS needs a Vulkan ICD speaking Venus serialization; Mesa's `venus` assumes Mesa infra), or cross-domain/Wayland. Venus is tested with NVIDIA proprietary host ≥570.86 ([Mesa docs](https://docs.mesa3d.org/drivers/venus.html)). Performance: Google "near native" ([chromeos.dev](https://chromeos.dev/en/posts/improving-vulkan-availability-with-venus)); Proxmox Nov 2025: 58 vs 92 FPS (**~63%**) on an iGPU ([lore.proxmox.com](https://lore.proxmox.com/all/20251110114032.125526-1-m.frank@proxmox.com/raw)). **Also the cheapest ramp**: boot inside crosvm/QEMU on day one, take over hardware later.

### (d) New OS as host, 4090 via VFIO to a Linux guest, frames relayed back

Your OS needs its own display: iGPU (enable in BIOS; Raptor Lake display engine is ~100K+ lines in i915/xe; UEFI GOP framebuffer is a weekend, 4K60 single head, no hotplug). Then Looking Glass-style relay: guest `looking-glass-host` (Linux backends: XCB, PipeWire) writes frames into IVSHMEM ([LG](https://looking-glass.io/docs/B6/install/)). Bandwidth: 33.2 MB/frame; **4K120 = 3.98 GB/s** per copy, three heads ≈ **8 GB/s**; HDR doubles. DDR5-5600 dual channel ≈ 85 GB/s, feasible, but guest copy-engine → sysmem (PCIe 4.0 x16 ~26 GB/s) → iGPU scan-out adds 1–2 frames latency, and the iGPU can't drive 4K120 over this board's HDMI. **Works for 60 Hz heads, bad for the 120 Hz gaming head.** Keep the 120 Hz monitor on the 4090 regardless.

**No DRM native context exists for NVIDIA** (AMD in Mesa 25.0, Intel experimental, freedreno, asahi — [QEMU docs](https://www.qemu.org/docs/master/system/devices/virtio/virtio-gpu.html)); native context is "within a few percent" of native ([XDC 2022](https://www.phoronix.com/news/DRM-Native-Contexts-FPS-VM)). Writing one for nouveau would be the first.

## 2. The Chrome OS model and relatives

- **crosvm** (Rust, ~350–400K LOC incl. tests): virtio block/net/fs/p9/gpu/snd/input/vsock/balloon/pmem/iommu/wayland/video/tpm, xHCI emulation for USB passthrough, vhost-user, VFIO PCI ([crosvm book](https://crosvm.dev/book/devices/index.html)). Wayland forwarding needs guest ≥5.16 with cross-domain ([crosvm Wayland](https://crosvm.dev/book/devices/wayland.html)).
- **Crostini/Borealis**: app → Xwayland → **sommelier** (proxy compositor in guest) → cross-domain → **exo** (Chrome's Wayland server). Borealis = modified Arch guest, Venus, resource manager boosting game processes ([chromeos.dev](https://chromeos.dev/en/posts/bringing-steam-to-chromeos)). Sommelier is "buggy" per Spectrum devs ([Spectrum list](https://inbox.spectrum-os.org/spectrum-discuss/20210309162556.ctiy3yfp7plkbdqs@x220.qyliss.net)). Zero-copy design (guest dmabuf → host import); proxy cost is marshaling, sub-ms.
- **gfxstream**: Android/Cuttlefish Vulkan forwarding; no public gfxstream-vs-Venus benchmark.
- **Spectrum OS**: Linux host, cloud-hypervisor/crosvm guests, `wayland-proxy-virtwl` (OCaml sommelier re-implementation) ([nixpkgs](https://mynixos.com/nixpkgs/package/wayland-proxy-virtwl)); also `wl-cross-domain-proxy` in Rust ([repo](https://zff.dev/drakulix/wl-cross-domain-proxy)).
- **Qubes GUI protocol**: grant refs via `WINDOW_DUMP`; dom0 `shmoverride.so` maps into Xorg MIT-SHM; R4.1 made daemon backend-neutral ([Qubes docs](https://doc.qubes-os.org/en/r4.3/developer/system/gui.html)). X11-only.
- **WSLg**: system distro runs Weston with RDP backend on FreeRDP; **VAIL** (shared memory via virtio-fs) vs RAIL (pixels over RDP), RDPAPPLIST channel, PulseAudio over RDP; GPU via `/dev/dxg` dxgkrnl paravirtualization; dGPU frames bounce through sysmem — "~50% overhead at 600 fps, near native at low fps" ([wslg](https://github.com/microsoft/wslg), [MS blog](https://devblogs.microsoft.com/commandline/wslg-architecture)). dxgkrnl still out of tree (v4 March 2026) ([Phoronix](https://www.phoronix.com/news/Microsoft-DXGKRNL-Linux-v4)). Lesson: "Linux apps as native windows on a foreign host" needs 3 pieces: a Wayland compositor in the guest with a custom backend, a shared-memory frame channel, a host-side window shell.

## 3. Drivers: write, port, or pass through

| Device | Linux size | From scratch | Verdict |
|---|---|---|---|
| NVMe (3 Samsung) | core ~300 KiB | **Easy**: admin+IO queues, PRP, MSI-X — 1.5–3K lines, a weekend or two | Write it |
| xHCI (Intel PCH) | ~614 KiB | **Medium**: rings, slots, hubs, bandwidth, quirks — 6–10K lines, 1–3 months | Write; or VFIO `00:14` group to Linux (drags in CNVi Wi-Fi) |
| igc (E3100X) | 511 KiB | **Medium**; no public I225/I226 datasheet (illumos inferred from Intel common code). ~3–5K lines | Write or pass through |
| iwlwifi AX211 | 5.5 MB driver + mac80211 2.6 MB + cfg80211 1.6 MB; 1.68 MB fw | **Hard**: multi-person-year. Genode dde_linux port exists, tracks LTS ([Genode](https://www.genode.org/download/release-archive)) | Pass through to Linux. Or USB Wi-Fi dongle |
| Bluetooth (AX211 BT = USB `8087:0033`) | net/bluetooth 1.8 MB + drivers 1.4 MB | **Hard** (L2CAP/RFCOMM/SDP/A2DP/HID) | Linux guest |
| Intel HDA | ~15–20K lines | **Medium**: CORB/RIRB, streams, codec widget graph — 3–5K lines for one codec | Later; `00:1f.3` can't be VFIO'd cleanly |
| USB Audio Class 2 (BTR17, Comica) | sound/usb 1.96 MB | **Medium**: isochronous, clock/feature units, async feedback — 3–6K lines | After xHCI |
| USB HID (kbd/mouse/DualShock/UPS) | usbhid 138 KiB; hid-playstation 53 KiB | **Easy**: report descriptor parser ~1.5K lines; UPS is HID Power Device class | Weekends |
| Thunderbolt/USB4 | 1.1 MB | **Hard**: NHI, ICM CM protocol, tunnels. BIOS at `none` today | Leave legacy or pass `00:1b.0` through |
| DP MST / HDMI 2.1 4K120 | driver-bound | Only Open RM does FRL; nouveau TMDS-only | Governs the GPU decision |

**IOMMU groups on this board** (predicted; verify after `intel_iommu=on`): PCH root ports (`1a.0, 1b.0, 1c.0, 1d.0`) have ACS → each child in its own group. CPU ports `01.0` (4090 + HDA function) and `06.0` (9100 PRO) separate. Problem: `00:14.0` xHCI + `00:14.2` + `00:14.3` CNVi Wi-Fi share one group ([Proxmox thread](https://forum.proxmox.com/threads/proxmox-usb-controller-passthrough-to-vm.157872/latest)); `00:1f.*` share another. **Passing Wi-Fi to Linux means passing the only xHCI** — your OS then owns USB only via the Maple Ridge USB controller `3a:00.0` (own group). Pragmatic split: Linux guest gets `00:14.*` (Wi-Fi, BT, rear USB) and `00:1b.0` (TB4); host keeps NVMe, igc, HDA, keyboard via TB4-attached hub.

## 4. Hypervisor choice

| Project | ≈ LOC | Scope |
|---|---|---|
| Hypervisor-101-in-Rust | ~5K | Bare-metal VMX/SVM, EPT, one guest — teaching |
| MiniVisor (C, UEFI) | ~9K | VT-x + EPT, thin hypervisor, no device model ([repo](https://github.com/tandasat/MiniVisorPkg)) |
| Jailhouse | ~9.9K core | static partitioning, needs Linux root cell |
| hvisor | ~55K | separation-kernel type-1, Rust |
| ACRN | ~130K | type-1 + Service VM device model |
| Firecracker | ~130K (~50K core) | KVM VMM, 5 virtio devices |
| Cloud Hypervisor | ~200K | KVM VMM, VFIO, virtio-gpu via vhost-user |
| crosvm | ~370K | KVM VMM + gpu/wayland/snd/vfio |
| KVM itself | ~90K | VMX+SVM, EPT, APICv, nested, PMU… |

Minimal in-kernel VMX for one Linux guest: VMXON/VMCS, EPT 2M/1G pages, VPID, exit handlers (CPUID, MSR, CR, I/O, EPT violation, HLT), LAPIC model + APICv/posted interrupts, TSC offsetting, SMP INIT/SIPI, direct `bzImage`/PVH load with generated ACPI, virtio block/net/console. **~8–15K lines Rust to boot Linux, 2–4 months.** VFIO-grade passthrough (DMAR, interrupt remapping, MSI-X routing, BAR/config emulation, hot reset, RMRR quirks) roughly doubles it; 4090 passthrough with resizable BAR + ROM shadowing + reset bugs is its own saga. ~1 person-year to "stable daily driver".

**Linux/KVM as host and AluminOS as privileged guest/UI layer** costs ~0 hypervisor work, 4090 at 100%, VFIO free, develop in a VM from day one. "Cheating" only as Xen dom0 is cheating. Swap the host for your own VMX layer later — the guest-facing virtio ABI stays identical.

## 5. Firmware and boot

- **Limine** (~40K LOC C): 12.3.1 (May 2026); protocol base revision 6, PE executables, Secure Boot hash checks ([ChangeLog](https://iczelia.net/git/limine/raw/ChangeLog)). Hands you: HHDM, memmap, framebuffer(s), RSDP, SMP bring-up, kernel file, modules, EFI system table. Weekend to boot.
- **ACPI library**: uACPI (~40K C, fuzzed, NT-compatible AML, faster than ACPICA) ([uACPI](https://github.com/uACPI/uACPI)); LAI (~11K); ACPICA (~230K). Pick uACPI.
- **Needed on this desktop** (tables present: APIC, MCFG, HPET, FACP, DMAR, DSDT+10 SSDTs, NHLT, TPM2, BGRT): `MCFG` → PCIe ECAM; `MADT` → LAPIC/x2APIC, IOAPIC; TSC-deadline + invariant TSC; `FADT` for reset and `\_S5` power-off (needs AML); `DMAR` for VT-d; skip `_PRT` by using MSI/MSI-X everywhere; `_OSC` on root bridge for native PCIe hot-plug (Thunderbolt). CPUID 0x1A for P/E core type. Nothing laptop-ish applies.

## 6. Effort triage

**Weekends (each):** Limine boot + HHDM; uACPI init; NVMe; USB HID (once xHCI exists); HID UPS; booting as a crosvm/QEMU guest with virtio-blk/net/gpu-2D; a Looking Glass-style shared-memory frame consumer at 4K60.

**Months (one person):** xHCI; igc; UAC2; HDA for one codec; a Venus-speaking Vulkan ICD or Wayland-client compositor bridging to a Linux host; a minimal VMX hypervisor booting a Linux guest with virtio.

**Person-year(s) regardless of AI help:** anything putting the 4090 under your own kernel (Open RM port + closed userspace hosting, or nouveau/NVK GSP port at ~50% perf and no HDMI FRL); VFIO-grade passthrough in a homegrown hypervisor; Intel display engine for the iGPU; iwlwifi + mac80211; Bluetooth classic; Thunderbolt software CM.

**Recommended shape:** Phase 1 — Linux host (minimal Arch or ChromeOS-like image) + nvidia-open + crosvm/cloud-hypervisor; AluminOS boots as a guest with virtio-gpu (2D, then Venus or cross-domain), virtio-snd/input/fs, shows Linux apps WSLg-style via a Wayland proxy; GPU native at 4K120. Phase 2 — native NVMe/xHCI/HID/igc, bare metal with the iGPU for the desktop head and a Linux VM owning the 4090 + `00:14` group via VFIO, frames relayed for 60 Hz heads. Phase 3 (optional, years) — GPU under your kernel, once Nova/NVK winsys stabilizes.
