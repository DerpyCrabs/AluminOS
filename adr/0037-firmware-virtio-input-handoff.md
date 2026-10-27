# ADR0037: Bounded firmware-to-native virtio-input handoff

Status: implemented, focused host tests and x86 link passed; independent review,
early contract integration and native input acceptance pending.
Date: 2026-10-26. Scope: pinned x86 q35/OVMF/Limine built-in modern virtio-input.

## Decision

Use the VIRTIO 1.2 PCI_CFG capability (type 5) to access the common status byte
before BAR sizing. The inspected **actual pinned QEMU implementation supports
this route**. This supersedes this ADR's initial assigned-MMIO design: no
provisional mapping, unknown BAR extent, fabricated size, or assigned-region API
is needed. The capability length is a register-layout bound, never a BAR size.

Keep a genuine exclusive unsized FunctionToken inside one Host admission; reset
logic belongs to `kernel/src/input_handoff.rs`, config/resource ownership to PCI
and the Host. The private affine reset receipt is bound to that exact token.
No AML/config operation can interleave and no reinitialization can invalidate
its completion before the Host consumes it.

This does not waive the historical-DMA obligation. Before allocator use, the
parent must capture a **new exact trusted launch declaration** that establishes
that these input queues were never initialized by the closed boot chain. A
private `boot_launch::VerifiedInputHandoff` carries that fact, separately from
DMA admission. Existing launch-v1/Verified alone cannot authorize this route.
No architecture-name check, numeric token or public success boolean may mint it.

## Why the boot premise applies only to this fixture

The exact Ubuntu OVMF package, source patches/build rules and actual CODE FFS
inventory establish transport binding with BME/decode enable, but no virtio-input
consumer; all included consumers reject input subsystem ID 18. The normal image
has no SMM or CSM implementation. Limine 12.9.4 has no virtio driver. The closed
launch has no input option ROM or external firmware/application path; its std
VGA option ROM is legacy-only and cannot execute through this no-CSM firmware.

This relies on trusted official package/release build correspondence, pinned
CODE/pristine VARS/bootloader/emulator/ROM artifacts, a fresh generated read-only
FAT and exact boot config, no user intervention and no later reconfiguration.
It is not reproducible-build proof or generic physical-hardware attestation.
The precise artifacts, hashes, source locations, actual binary driver inventory,
qualifications and test logs are in the
[implementation evidence](../audits/2026-10-26-input-handoff-implementation.md).
Unknown/changed provenance must fail before reliance on reusable memory.

## Transaction

1. Authenticate genuine Host inventory/root/MCFG, live identity/class/header,
   subsystem, command and BAR words. Reject unsupported headers and enabled
   ATS/PRI/PASID. Retain exclusive config lease and permanent unsized function
   ownership before any mutation. Existing ordinary claim still requires BME off.
2. Rewalk the finite live conventional capability chain against inventory.
   Require modern 1af4:1052, exactly one common and one PCI_CFG capability,
   valid non-overlapping payload extents, common length >=56, valid assigned
   memory BAR low slot and checked offset arithmetic. No BAR physical access.
3. Driver writes/verifies PCI_CFG BAR, offset=common+20 and length=1. The data
   window is read/written as u8. Require **initial status zero**; unexpected
   nonzero state is denial, not authorization for late active-device takeover.
4. Write status zero; read until zero, bounded at 1024 reads. Produce the private
   token-bound ResetComplete receipt only after completion. It cannot escape the
   single admitted transaction. Failed/reset-incomplete ownership is retained
   and Host admission poisoned; **do not disable BME before proved reset**.
5. Recheck unchanged identity/command/BARs, clear BME with a 16-bit command write
   and verified readback. Reuse `size_bars` and its verified decode-disable,
   paired probes/restoration and existing full translation/exclusion/mapping
   validation. Check the common layout against the actual measured BAR.
6. Publish Device only after all validation. Sizing snapshots the BME-cleared
   command and never restores firmware BME. All failure claims remain retained.
   Preserve B1: uncertain decode cleanup poisons shared Host admission, including
   existing Device/Bar handles. BME disable alone is not a DMA completion proof.
7. Native initialization/DMA-domain permission remains a later separate action.
   No changes to `input_device.rs` or DMA domains are part of this handoff.

API: `input_handoff::claim(host, root, inventory, index, &VerifiedInputHandoff,
&mut ClaimStage) -> Result<Device>`. New diagnostics: InputReset, BusMasterClear.
No new public unsafe API; exact unsafe counts are in the evidence report.

## Evidence and acceptance boundary

Focused Spark2 host tests passed (six handoff, eleven PCI including B1), with a
concrete red/green idle-BME regression. x86-only test-input release image linked.
No VM or live capability inventory was run by this implementation task. Actual
runtime must authenticate capability 5 and observe zero/reset completion; source
support is not claimed as runtime success. Parent owns the early proof/contract,
call sites, policy, independent review and subsequent QEMU acceptance.

The earlier failure was ordinary `BusMasterEnabled` denial, not serial loss or a
CPU exception; see the [retained x86 diagnosis](../audits/2026-10-26-x86-device-serial-diagnosis.md).
No general takeover of firmware-active DMA is authorized. Such hardware requires
a pre-allocation reset by an earlier trusted owner or independently protected
historical DMA targets and its documented completion protocol.
