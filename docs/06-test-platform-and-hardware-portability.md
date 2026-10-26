# 06 · Test platform (QEMU) and staying portable to real hardware

## Why QEMU and not something else

| VMM | Verdict for OS development |
|---|---|
| **QEMU** (q35 machine, KVM or TCG) | The only one with all of: gdbstub with reverse execution, deterministic record/replay (TCG only), `isa-debug-exit`, trace points per device (`-trace`), `-d int,guest_errors`, snapshots (`savevm/loadvm`), and device models for every class this machine has: NVMe, xHCI (`qemu-xhci`), Intel NIC (`igb` since 8.0 is the closest sibling of igc; `e1000e`), Intel HDA, AHCI, ICH9, virtio-*, `ivshmem`, **VFIO passthrough of real PCIe devices**, `usb-host` passthrough of real USB devices. |
| crosvm / cloud-hypervisor / Firecracker | KVM-only, virtio-only, no legacy or emulated real devices, weak debugging. Fast guests, useless for driver work. Not for us until Phase 2 when AluminOS *is* the host. |
| Bochs | Cycle-accurate, very slow, excellent for the first 500 lines of boot code. Optional. |
| VirtualBox / VMware | Closed, no gdbstub or replay. No. |

Modes: **KVM** (`-accel kvm -cpu host`) for speed and realistic CPUID/MSRs; **TCG** for record/replay and reverse debugging (`-icount shift=auto,rr=record,rrfile=…`), since replay is incompatible with KVM. Nested VMX is enabled on this machine (`kvm_intel nested=Y`), so AluminOS's own hypervisor can be developed inside QEMU/KVM too.

QEMU is not currently installed here (`qemu-full` or `qemu-desktop` from Arch; note the root volume is at 97 %, free space first).

## Reference QEMU board

```
qemu-system-x86_64 -machine q35,accel=kvm -cpu host -smp 8 -m 8G \
  -drive if=pflash,format=raw,readonly=on,file=OVMF_CODE.fd \
  -device nvme,drive=root,serial=al0 -drive id=root,if=none,file=aluminos.img,format=raw \
  -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0 -device usb-mouse,bus=xhci.0 \
  -device igb,netdev=n0 -netdev user,id=n0 \
  -device intel-hda -device hda-duplex \
  -device virtio-gpu-gl-pci -display gtk,gl=on \
  -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
  -serial stdio -no-reboot -d guest_errors
```

Swap `virtio-gpu-gl-pci` for `-device vfio-pci,host=XX:00.0` to hand a real NVIDIA card to the guest; add `-device usb-host,vendorid=0x1d50,productid=0x615e` to hand the Slimboard (or the DualShock, the FiiO DAC, the UPS) to the guest's xHCI for real HID/UAC2 testing without leaving the VM.

**GPU bring-up inside a VM.** The absence of an AD102 emulator is mitigated by VFIO: with `intel_iommu=on`, a Turing-or-newer card is passed into a QEMU guest and the GSP driver is developed there. A hang kills the VM, not the machine; the serial log and gdbstub survive; the card is reset by VM restart (consumer NVIDIA cards reset reliably). This machine cannot do that for the 4090 while the host displays on it (iGPU disabled; one PCIe slot), so this is a second-box activity, or the iGPU is enabled for the host and the 4090 is passed through in a dedicated dev session.

## Test harness (build before the kernel)

- Each integration test is its own kernel image; the harness boots it with a timeout, reads the serial log, and maps `isa-debug-exit` codes to pass/fail. Unit tests run on the host as normal Rust tests against the same crates.
- Snapshots: boot once to "drivers up", `savevm`, and run test batches from the snapshot in seconds.
- Record/replay on TCG for any flaky failure; agents get a deterministic reproduction and reverse-step.
- A self-hosted CI runner on this machine (KVM available) plus the second physical box as a hardware runner: PXE/HTTP boot the image, serial capture, USB-controlled power, camera on the screen for the display tests.

## Architectural rules that keep the switch to hardware a no-op

1. **Two board definitions, one driver set.** `board/qemu-q35` and `board/z790-pgitx` differ only in a quirk table, the early-console choice, and which devices exist. Everything else is discovered: PCIe via MCFG/ECAM, CPUs via MADT, memory via the Limine map, timers via CPUID 0x15 / HPET. Never hardcode QEMU's addresses.
2. **Device-class traits, two implementations.** Block, net, input, display, audio are traits. virtio drivers and real drivers (NVMe, igc, xHCI, HDA, GSP) implement the same traits; nothing above the driver layer can tell which is present. QEMU runs with virtio for speed *and* with emulated real devices for driver tests.
3. **DMA API from day one.** Distinct `PhysAddr`, `VirtAddr`, `DmaAddr` types; drivers obtain DMA addresses through a mapper (identity today, IOMMU later). Bounce buffers possible but off. No driver assumes `dma == phys`.
4. **MSI-X everywhere.** No legacy INTx or `_PRT` dependence; IOAPIC only for the few fixed sources. QEMU and the Z790 both support it.
5. **Cache attributes and ordering done to spec.** MMIO mapped UC, framebuffers/GPU sysmem WC via PAT, explicit `volatile` and fences on every doorbell and descriptor publish. QEMU on TCG tolerates missing fences; KVM partially; hardware does not. Write to the datasheet, test against QEMU, confirm on hardware.
6. **Firmware-provided facts only via ACPI/UEFI.** uACPI from the start; `_S5` for power-off, `_OSC` for native PCIe hot-plug. No "QEMU gives us X" shortcuts outside `board/qemu-q35`.
7. **QEMU-only features behind the board.** `isa-debug-exit`, `fw_cfg`, virtio-console live in the QEMU board only. The hardware board's early console is different, see below.
8. **Hybrid cores as an abstraction.** QEMU cannot present P/E topology; the scheduler takes a core-type table from CPUID 0x1A at boot, which on QEMU is "all P". Nothing else changes.
9. **SMP and timers portable.** Limine does INIT/SIPI; TSC-deadline + invariant TSC on both. HPET as fallback only.
10. **Real hardware every week, not at the end.** Each driver is QEMU-first, then runs on the second box within days. The hardware runner is in CI from the first NVMe driver.

## Early console on the Z790 PG-ITX/TB4

There is no COM header and the one PCIe slot holds the GPU, so the classic PCIe 16550 card is out. This board's xHCI exposes the **USB Debug Capability (DbC)** [measured: `/sys/bus/pci/devices/0000:00:14.0/dbc*` present]. DbC is implemented by the xHCI hardware: the target OS programs a few DbC registers and gets a bulk-pipe serial console over a USB 3 A-to-A debug cable, with **no USB host stack on the target**. Linux on the other machine is the host side (`usb_debug`/`xhci_dbc`). Target-side DbC is ~1 K lines and is the right early console for this machine. Until it exists: framebuffer log via the UEFI GOP, plus `igc` UDP netconsole once the NIC driver is up.

## Order

1. Harness + `board/qemu-q35` + serial + debug-exit, before any kernel feature.
2. Kernel core on KVM; record/replay on TCG for anything flaky.
3. Drivers against QEMU's NVMe, `qemu-xhci`, `igb`, `intel-hda`; USB devices via `usb-host`.
4. Second box: PXE boot, DbC or PCIe-serial console, same images. Hardware runner in CI.
5. GPU: VFIO a Turing+ card into QEMU on the second box; nouveau RPC trace as oracle (see `02`, §3).
6. Hypervisor under nested KVM, then on the second box bare metal.
