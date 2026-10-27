# Exact Spark3 QEMU source evidence

Installed `qemu-system-arm 1:8.2.2+ds-0ubuntu1.18`, source package `qemu` at the
same version. `/usr/bin/qemu-system-aarch64` SHA256:
`e19e11bd054ccf0f3cfcea8e0acdcc4288de6abd2ed6c30f743092c362eb2673`.
This is evidence for this installed ARM binary's published source package,
not the separately built x86 QEMU derivative and not a reproducible-build claim.

All downloaded archives and patched source remain at
`spark-3:/home/crab/Projects/AluminOS-runs/aavmf-qemu-source/`.
`apt-get source qemu=1:8.2.2+ds-0ubuntu1.18` extracted orig plus full Ubuntu series.
No source was modified, built or tested. The added deb-src configuration uses the
existing Ubuntu archive keyring; no unauthenticated option was used. Retained
InRelease verifies with that keyring (`inrelease-signature.txt`). The complete
main/source/Sources SHA256 matches its signed InRelease entry; the exact package
record in that index matches all three downloaded archive SHA256s. See
`authentication-verification.json` and `authenticated-source-record.txt`.
NVIDIA PPA refresh failures in apt-update.log concern unrelated indexes; the
Ubuntu source index was fetched and separately checked. Retained source files are
byte-for-byte copies from the extracted Ubuntu-patched tree, hashed in
`retained-source.sha256`.

## Boot block reset

The derivative firmware source `VirtioBlk.c:1033–1049` registers an
ExitBootServices callback and calls `SetDeviceStatus(...,0)`; see sibling retained
firmware evidence. `firmware/VirtioMmioDeviceFunctions.c:106–117` implements this
as the actual MMIO status write, returning afterward.

For this exact QEMU, `source/hw/virtio/virtio-mmio.c:418–437` handles that write:
it stops ioeventfd when DRIVER_OK is clear, calls virtio_set_status, then on zero
calls virtio_mmio_soft_reset. That function (71–81) calls virtio_bus_reset before
returning. `virtio-bus.c:102–110` stops ioeventfd and directly calls virtio_reset.
`virtio.c:2125–2161` calls the device reset callback, clears status/features and
resets every virtqueue. Queue reset (2073–2090) zeros desc/avail/used and drops the
region cache. `virtio-blk.c:1235–1258` synchronously acquires the block AioContext,
executes blk_drain, purges queued requests and checks dataplane stopped.
`block/block-backend.c:2087–2105` drains the backend and waits for in-flight
requests to reach zero. These are direct calls on the status-write path, with
backend drain before queue addresses are forgotten and before the MMIO handler
returns. This supports boot block quiescence before ExitBootServices returns for
the parent's exact emulated topology. It makes no generic physical-device claim.

## Modern PCI status reset and PCI_CFG

`virtio-pci.c:1611–1626` handles common configuration STATUS: stop ioeventfd,
set status, and when zero call virtio_pci_reset directly. Reset (2279–2296) calls
virtio_bus_reset, then clears proxy queue enabled/reset/num and all queue addresses.
The shared reset clears actual virtqueues as above. For an authenticated
never-initialized input requester this is not a claim that BME started clear.

PCI_CFG config writes (740–783) first use pci_default_write_config. A write to
PCI_COMMAND clearing MASTER disables the device, stops ioeventfd and removes
DRIVER_OK. Capability data access uses its offset and length 1/2/4 to directly
invoke virtio_address_space_write. Lookup (602–617) selects the registered virtio
memory region, independently of guest BAR decode mapping. Dispatch (633–668)
calls memory_region_dispatch_write; reads follow the equivalent direct path.
Thus parent pre-BAR status/reset accesses through PCI_CFG reach the same common
status handler. PCI_CFG is installed at 2043–2084 and config hooks at 2099–2100.
BME clear is still the parent's separately observed admission condition.

## RAMFB and actual ROM search

**An empty `-L` does not remove defaults.** `system/vl.c:3054–3059` appends the
specified directory; `vl.c:2533` unconditionally adds default firmware paths.
`system/datadir.c:33–64` first tries the requested filename directly (including
relative current directory), then the configured search list. Exact binary
`-L PATH -L help` output is retained in `explicit-L-plus-defaults.txt`: explicit
PATH followed by `/usr/share/qemu`, `/usr/share/seabios`, `/usr/lib/ipxe/qemu`.
This was an option/help inspection, not a guest run.

`hw/display/ramfb.c:ramfb_setup` explicitly calls
`rom_add_vga("vgabios-ramfb.bin")`. `hw/core/loader.c:1240–1242` loads it as a VGA
ROM; `rom_add_file:1091–1099` searches then falls back to the filename directly.
At 1126–1149 it publishes the successful load as `vgaroms/vgabios-ramfb.bin` in
fw_cfg. The parent must pin the real blob and make it the first successful search
result, while ruling out a same-name file in the process working directory.
Do not describe this configuration as having no external ROM or removed defaults.

Retained `vgabios-ramfb.bin` comes from installed `seabios 1.16.3-2`:
28,672 bytes, SHA256 `547afbe25102dd113e6c6c20a84d135e252ad2ba0d35521c097abbe16b85c29a`.
`ramfb-rom-header.json` records direct byte inspection: 55aa legacy signature,
56×512-byte legacy image length equal to the whole file, zero checksum, initial
x86 jump opcode e9, zero PCI data-structure pointer, no PCIR signature and no
EFI ROM signature. It is a single legacy x86 VGA image, with no EFI image chain.
The ARM firmware has no x86 CSM; the blob is not an AARCH64 EFI network consumer.
Pinning the whole blob still closes the actual loader input independently of
that execution observation.

## Other requests in the bounded launch

`hw/arm/virt.c:1238–1280` selects the explicit pflash backing and performs named
BIOS lookup only if a -bios firmware name is supplied. The parent's explicit
CODE/VARS pflash paths therefore supply firmware; no additional default BIOS
name is loaded here. `virt.c:1052–1092` creates MMIO transports without ROM inputs.
Implicit virtio block attaches through those transports and its backend image is
separately pinned/closed by the parent. RAMFB's standalone device requests only
the VGA ROM above. `hw/virtio/virtio-input-pci.c` forces modern transport and sets
input class IDs, with no romfile default. The inherited generic PCI path
`hw/pci/pci.c:2350–2352` returns without loading when romfile is null or empty.
No NIC is in this input-only topology. Adding one requires separate review of
its EFI ROM default plus explicit suppression or pinning; this evidence does not
pre-authorize it. Additional devices, -bios, option ROMs or user overrides fall
outside this finite source argument.
