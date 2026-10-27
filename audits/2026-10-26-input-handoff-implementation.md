# x86 idle-input handoff: implementation and retained evidence

2026-10-26. Implementer report; independent review and native input acceptance
remain pending. No VM, local build, Spark1, ARM target, agents or commits.

## Exact premise and limits

For this closed x86 fixture, the built-in modern virtio keyboard/tablet queues
were never initialized by the boot chain before kernel allocator use. This is
an explicit trusted boot-chain premise, not a fact deduced from BME or one zero
status read. A new exact early module contract must authorize it; launch-v1 alone
cannot. The parent owns capture, declaration, call sites and policy registration.

Evidence was inspected from the actual installed Ubuntu package, its exact source
package and patched build composition, the actual firmware-volume inventory, the
pinned QEMU build/source, and Limine source/release pins. Trust in the official
Ubuntu package and Limine release build correspondence is explicit. No claim of
reproducible firmware/bootloader builds or formal binary equivalence is made.

* Spark2 `dpkg-query -s ovmf`: source edk2, version `2024.02-2ubuntu0.10`, arch all.
  Downloaded `https://archive.ubuntu.com/ubuntu/pool/main/e/edk2/ovmf_2024.02-2ubuntu0.10_all.deb`
  SHA256 `78a6a3a4ffa666f1cb25e9069e4ec9270b5ceac7987b6eefc2674bd3f58a1473`.
  Extracted `usr/share/OVMF/OVMF_CODE_4M.fd` exactly matches installed and pinned
  `ad23261d43116abc3747d59a7837fbf578c9586a8993f4eeba064cd07eccb083`.
  Pristine VARS pin is `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e`.
* Exact source `.dsc` records original tar SHA256
  `3986e42620845cf799ed2cc863fe97603a433e64842e335fe8f4746d9b3b5b21`
  and Debian patch tar SHA256
  `590bbf0244e81e689ce325304c45fe20ac2d5ad9682470e3bc84352e2b1970fd`;
  downloaded bytes match. Applied every enabled `debian/patches/series` entry.
  `debian/rules:130–146` builds normal CODE using X64, GCC5, RELEASE,
  `OvmfPkg/OvmfPkgX64.dsc`, OVMF_4M_FLAGS (FD_SIZE_4MB, TPM2, network/CC options).
  It does not use the separate SECBOOT/SMM flags. DSC defaults SMM_REQUIRE=FALSE.
* Parsed the exact CODE with `uefi-firmware-parser --color never -b`; retained
  complete `ovmf-ffs.txt`. Actual FFS names include VirtioPciDeviceDxe, Virtio10,
  VirtioBlkDxe, VirtioScsiDxe, VirtioRngDxe, VirtioSerialDxe, VirtioFsDxe,
  VirtioNetDxe and VirtioGpuDxe. No virtio-input, SMM or CSM driver appears.
  This agrees with patched FDF and its conditional SMM block. Ps2KeyboardDxe
  handles the distinct PS/2 controller, not PCI virtio-input.
* `Virtio10BindingStart` parses capabilities, enables BME/decode and publishes
  the transport protocol; it does not set status, program queue addresses, or
  notify queues. Legacy transport rejects modern ID 0x1052. All included virtio
  consumer Supported methods check their subsystem ID (1,2,3,4,8,16,26), not
  input ID 18. PlatformBootManager's additional protocol visitor handles only
  console ID 3. Thus generic BME enable is consistent with uninitialized input.
  No SMM input owner persists in this normal OVMF image.
* Limine release 12.9.4 archive pin
  `9880cc04681262214db9b824ed8a5c55296955027d8caa9f55ab52a6dd85d6a0`,
  BOOTX64.EFI pin `8a7214bfd8b9a044b780f1e71b2752dc12ecc25c06b9cf39ac6a0a341c802282`.
  Retained v12.9.4 source tar; C/H/S scan has no virtio references. Its
  `common/lib/misc.c` ExitBootServices handoff is not a reset receipt.
* Correct Spark2 executable is
  `/home/crab/qemu-tsc-deadline-invtsc/build/qemu-system-x86_64`, independently
  hashed `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`.
  Its source is `/home/crab/qemu-tsc-deadline-invtsc/src/qemu-8.2.2`.
  The separately retained `qemu-system-x86_64-frozen` is the older 655a... build;
  it was not substituted. Existing ADR0015/runtime audits retain build review.
  Copied actual invtsc `proof/provenance.txt` and virtio PCI/input source here.
* QEMU input PCI classes supply no option ROM. The exact launch contains no
  `-option-rom`, ROM override, external backend, extra EFI application or NIC.
  The pinned std VGA ROM SHA256 is
  `651513519f9e0d5b99d3b051a8f5c68db69e987339b59a441d371068c34c146b`;
  inspected PCIR code type 0, last-image 0x80: a sole legacy image, not EFI.
  OVMF's no-CSM build cannot execute it. The complete frozen ROM directory is
  checked against manifest SHA256
  `ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`.

Harness qualification: only a fresh generated read-only FAT containing kernel,
limine.conf, launch-contract and EFI/BOOT/BOOTX64.EFI, exact timeout-0 Limine
configuration, fresh pinned VARS, the closed validated options and frozen ROMs.
No user firmware/shell intervention, injected boot-time keys, external EFI loads,
firmware/SMM reconfiguration or QMP topology mutation is permitted by the premise.
`xtask/src/main.rs` generates these inputs in a unique invocation and verifies
pins; `xtask/src/launch.rs` rejects unreviewed options/devices. This is not a claim
that arbitrary supplied FAT trees are exhaustively validated. Harness immutability
and trusted release provenance remain assumptions, not guest self-attestation.

## PCI_CFG route and authority

Actual invtsc source `hw/virtio/virtio-pci.c:745–809,2007–2047` creates capability
5, makes BAR/offset/length/data writable, and routes data reads/writes through
`virtio_address_space_{read,write}`. Length 1 dispatches a byte into the actual
common MemoryRegion; offset +20 reaches common status, and zero writes invoke
virtio reset (`:1575–1590`). No guest BAR address or memory mapping is consulted.
The implementation ignores the selected BAR in this QEMU dispatch; our driver
still sets/verifies the spec-required BAR field, so it does not rely on that
QEMU shortcut. VIRTIO 1.2 §4.1.4.9 specifies this config-data access method.

No new live guest PCI capability dump was taken here. Capability availability is
established from the pinned implementation and must also pass the new bounded
live authentication; missing/changed capability fails closed. Source support is
not recorded as a successful guest handoff.

Host retains a genuine FunctionToken for an unhealthy, exclusive **unsized**
function before any window write. The complete sequence stays inside one
`Host::with` admission, so no AML/reentrant config user can interleave. Only the
private driver `ResetComplete<'a>` receipt can certify this exact borrowed token;
no safe constructor, bool or numeric token escapes. No reinitialization can occur
between receipt creation, consumption and command/BAR transaction.

Driver logic authenticates the inventory/live conventional chain and bounded
payload extents, modern identity, command and BAR encoding. It selects exactly
one common and one PCI_CFG cap, rejects high BAR halves/unassigned BARs and
invalid arithmetic, programs/verifies only the PCI_CFG status-byte window,
requires initial status zero, writes zero, and waits at most 1024 reads for zero.
The Host then rechecks identity/assignment, verifies a 16-bit BME clear and DMA
translation state, calls unchanged `size_bars`, and performs full existing BAR
translation/exclusion/mapping checks. Driver common layout must fit the measured
BAR. The measured command snapshot has BME off, so sizing never restores firmware
BME. No guessed BAR extent, provisional MMIO, DMA-domain or input-device change.

Failure before proved reset poisons shared Host admission without clearing BME.
Failure after reset retains ownership/resources and uses existing B1 cleanup:
unverified command-disable cleanup poisons all existing Host handles. Successful
handoff grants Device resources only, not DMA permission.

## API, unsafe count, checks and freeze

`input_handoff::claim(host, root, inventory, index, &boot_launch::VerifiedInputHandoff,
&mut pci_device::ClaimStage) -> Result<pci_device::Device>` (normal Host lifetime).
New stages: InputReset, BusMasterClear. Existing claim/claim_diagnosed stay strict.
The parent's private-field proof has no runtime constructor at this evidence
boundary; capture/contract review must finish before enabling the call site.

Unsafe syntax counts in final files: acpi_host **36 total** = 26 blocks + 8 unsafe
functions + 2 unsafe impls (this change adds two byte-access blocks); pci_device
**0**, input_handoff **0**. No new public unsafe API. Parent owns budget update.

Spark2 only, CARGO_BUILD_JOBS=8:

* Red: restored the old BME-on denial at the production handoff seam; idle-BME
  positive test fails with Denied, five negative/extent tests pass.
* Green: six `input_handoff` tests pass; eleven `pci_device` tests pass, including
  B1 existing-handle revocation, command/BAR fault cleanup and no BME restoration.
* `cargo rustc -Zbuild-std=core,alloc -Zbuild-std-features= --offline
  -p aluminos-kernel --bin aluminos-kernel --release --target x86_64-unknown-none
  --features test-input` links, 10.64s. Initial --locked attempt stopped because
  parent Cargo.lock lacked its new aluminos-desktop kernel dependency; offline
  updated only that dependency in the isolated remote copy. Parent was notified.
  This links the current image but does not exercise a guest handoff; the parent
  had not enabled the handoff call site. No subsequent target/check reruns.

Remote frozen source/logs:
`spark-2:/home/crab/Projects/AluminOS-runs/input-handoff-focused/`.
Local evidence: `target/remote-evidence/spark-2/input-handoff-focused/`.
`source-manifest.json` SHA256
`3e0455d1473b3d7ed493809f1306a92dd83b2adf269691b822c7a86fe6f9f13c`.
`evidence-manifest.json` SHA256
`d18e66a67ef7cbbdb94c3013c8d4ef2610fc86e9980770cfb14f0f8f06a17d0f`.
The latter covers logs, package/source archives, FFS inventory, build records and
final-owned-source. The only post-link implementation edit is explanatory SAFETY
comments beside the two new byte accesses; final-owned-source records it.
