# ADR0044: Exact OVMF variant without VirtioNetDxe flash binding

Status: built and statically inspected; new platform pin awaiting independent
review, parent contract integration and x86 guest acceptance.
Date: 2026-10-26.

## Decision

Build the exact Ubuntu edk2 2024.02-2ubuntu0.10 original source plus its complete
enabled Debian patch series, deleting only the single
`INF OvmfPkg/VirtioNetDxe/VirtioNet.inf` line from `OvmfPkg/OvmfPkgX64.fdf`.
Preserve all other bindings and standard X64 RELEASE/GCC5 OVMF_4M_FLAGS. Do not
remove the general networking stack or change the DSC/module implementation.

The official firmware includes VirtioNetDxe; therefore [ADR0037](0037-firmware-virtio-input-handoff.md)'s
input-consumer absence premise cannot apply to networking. This finite variant
removes the built-in consumer for modern PCI 1af4:1041, enabling a separately
reviewed closed-boot premise. It does not itself activate native admission or
establish driver/stack/HTTPS success.

## Exact build and artifacts

[Recipe, pins and retained evidence](../toolchains/firmware/README.md) live entirely
under `toolchains/firmware/`. Source archives were restored from the retained
input-handoff provenance to a fresh Spark2 directory and verified against the
retained `.dsc`; no upstream substitution occurred. The source-before manifest
was independently reproduced from those archives and the complete patch series.
Only OvmfPkgX64.fdf differs afterward; the one-line patch preserves line endings.

Normal OVMF flags retain CC measurement, TPM2, HTTP boot, IPv6 and TLS, with
FD_SIZE_4MB and Ubuntu vendor/version/date PCDs. SMM_REQUIRE remains FALSE; no
SECBOOT/SMM flags were added. Cross compilation uses GCC 13.3.0 under the GCC5
toolchain profile and binutils 2.42, NASM 2.16.01, IASL 20230628, Python 3.12.3,
make 4.3. Native host utilities run on Spark2; firmware target is exclusively X64.
Maximum concurrency eight jobs. Successful firmware build took 44 seconds.
Exact command, tool hashes, source manifests and logs are retained. An initial
PCD argument quoting failure was corrected without a firmware source change.

| Artifact | Bytes | SHA256 |
|---|---:|---|
| OVMF_CODE_4M.no-net.fd | 3653632 | `6e527194bc808337734b2a9aaf2664e509f0668d0a6c29790857a8c0cefc4cb4` |
| OVMF_VARS_4M.no-net.fd | 540672 | `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e` |

VARS is byte-identical to the old pristine pin. CODE is a **new pin**. This is not
a reproducible-build claim or binary equivalence to Ubuntu's CODE; it relies on
trusted retained source provenance and the recorded build toolchain.

## Actual FFS and source binding evidence

uefi_firmware 1.16 parsed the emitted compressed CODE volumes. Relative to the
retained official inventory, 127 named modules become 126: only VirtioNetDxe and
FFS GUID `a92cdb4b-82f1-4e0b-a516-8a655d371524` disappear (plus one padding file).
No other nonpadding GUID is removed or added. No virtio-input, SMM or CSM module
is present. Both actual inventories, verification output and source excerpts are
retained; presence of VirtioNetDxe build outputs is expected because the DSC
remains unchanged and does not imply flash inclusion.

Remaining virtio consumers explicitly reject other subsystem IDs:

| Consumer | Required subsystem | Source guard |
|---|---:|---|
| VirtioBlkDxe | 2 | VirtioBlk.c:670 |
| VirtioSerialDxe | 3 | VirtioSerial.c:509 |
| VirtioRngDxe | 4 | VirtioRng.c:496 |
| VirtioScsiDxe | 8 | VirtioScsi.c:1295 |
| VirtioGpuDxe | 16 | DriverBinding.c:633 |
| VirtioFsDxe | 26 | DriverBinding.c:50 |

None binds subsystem 1 or 18. PlatformBootManagerLib's additional protocol visitor
handles console 3 only (`BdsPlatform.c:1252`); its earlier special PCI handling is
entropy 4. The removed VirtioNetDxe guard accepted subsystem 1. The complete
protocol-INF scan is retained, including nonselected platform/library references.
Virtio10BindingStart computes subsystem=deviceID-0x1040, parses capabilities,
enables BME/decode and installs the transport protocol without initializing queues.
Legacy VirtioPciDeviceDxe does not bind the modern ID. Thus transport presence is
compatible with never-initialized queues, **not** proof of disabled bus mastering.

## Mandatory closed-platform qualifications

A new parent-authenticated launch contract must bind this exact CODE hash,
fresh pristine VARS, exact emulator and complete ROM manifest, fixed Limine image
and configuration, and a closed freshly generated read-only FAT. No external
boot/media/EFI application/driver, boot-key intervention, retained mutable VARS,
firmware reconfiguration or later topology mutation may be allowed. Preserve the
reviewed bootloader absence of virtio queue initialization; no generic physical
hardware or arbitrary FAT attestation is claimed.

**The NIC option ROM is a separate consumer path.** The pinned QEMU source
`hw/virtio/virtio-net-pci.c:73` sets `k->romfile = "efi-virtio.rom"`. The new launch
must explicitly suppress it (validated empty romfile) and reject ROM overrides,
additional NICs and external network EFI drivers. The old std VGA ROM qualification
is different: its sole legacy image cannot execute in this no-CSM firmware.
Do not transfer that conclusion to the NIC's EFI ROM. Keeping NetworkPkg is safe
for this premise only when no external SNP-producing network consumer can bind.

The parent must implement and review a new requester-specific launch proof and
bounded handoff, including observed reset completion and verified BME clear before
ordinary BAR sizing/admission. Initial zero status, BME clear alone, or this image
build is not a DMA-completion receipt. Reusing VerifiedInputHandoff or assuming
that attaching virtio-net under the old CODE never initialized queues is invalid.

No old artifact, parent launch/harness/contract, or admission policy was edited.
No QEMU, ARM firmware, local build/test, agent or commit was run. Parent owns
integration and x86 guest validation, then native host HTTPS acceptance.
