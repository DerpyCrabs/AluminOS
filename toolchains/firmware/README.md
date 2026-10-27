# Pinned OVMF without the built-in virtio-net consumer

See [ADR0044](../../adr/0044-ovmf-without-virtio-net.md). This is a new firmware
artifact awaiting parent launch-contract review and x86 guest validation, not an
accepted platform and not evidence that the native network driver works.

The emitted images are in `evidence/artifacts/`; SHA256 pins are in `pins.json`.
Only `OvmfPkg/OvmfPkgX64.fdf` changes: remove its one VirtioNet INF entry, preserving
CRLF. The DSC still builds the module; it is deliberately absent from flash.
The standard networking stack, shell, other virtio consumers and transport remain.

## Rebuild on Spark2 only

Exact retained inputs live locally at
`target/remote-evidence/spark-2/input-handoff-focused/provenance/` and remotely at
`spark-2:/home/crab/Projects/AluminOS-runs/ovmf-no-net-0044/provenance/`.
The old named remote evidence directory lacked the archives, so this run restored
the retained bytes; it did not substitute QEMU's bundled edk2 or fetch newer edk2.
`prepare.py` checks all three input hashes, cross-checks the archives against the
retained `.dsc`, and applies every enabled Debian series entry. This hash check
preserves the prior provenance chain; it is not a new OpenPGP signature validation.

On Spark2, choose new, nonexistent SOURCE and existing empty EVIDENCE paths:

```sh
python3 prepare.py PROVENANCE SOURCE > EVIDENCE/prepare.log 2>&1
./build-no-net.sh SOURCE EVIDENCE > EVIDENCE/session.log 2>&1
```

The recipe uses the exact `debian/rules` normal OVMF_4M_FLAGS: X64, RELEASE,
GCC5, FD_SIZE_4MB, CC measurement, TPM2, HTTP boot, IPv6, TLS, and the Ubuntu
vendor/version/release-date PCDs. SOURCE_DATE_EPOCH is the Debian changelog timestamp
1790178028; release date is 09/23/2026. GCC5_BIN=x86_64-linux-gnu- supplies the X64
cross tools on Spark2. Native BaseTools are build-host utilities, not ARM firmware.
Both make and firmware build are limited to eight jobs; no test suite is invoked.

Installed prerequisites: gcc-x86-64-linux-gnu, nasm, acpica-tools, uuid-dev and
python3-venv. Tool records: GCC 13.3.0, binutils 2.42, NASM 2.16.01, IASL 20230628,
Python 3.12.3, make 4.3. `evidence/toolversions.txt` and
`tool-executables.sha256` retain package versions and executable hashes.

Actual build: `spark-2:/home/crab/Projects/AluminOS-runs/ovmf-no-net-0044/`.
`evidence/build-command.txt` contains shell-replayable exact flags. The first
metadata pass failed on excess PCD quotation; `build-first-pcd-quoting-error.log`
retains it. `resume-build.sh` in the remote root executed the corrected args on
the same source; final `build.log` records success in 44 seconds. Earlier wrapper
checks rejected the archive's preexisting Conf README and inherited shell args;
those wrapper errors were corrected before compilation. The consolidated script
includes all corrections; a second full build was not performed.

## Inspect actual firmware volumes

On Spark2 this run used an isolated venv with `uefi_firmware==1.16` and
`future==1.0.0` (installation record retained). Execute:

```sh
uefi-firmware-parser --color never -b EVIDENCE/artifacts/OVMF_CODE_4M.no-net.fd > EVIDENCE/ovmf-no-net-ffs.txt
python3 verify-inventory.py PROVENANCE/ovmf-ffs.txt EVIDENCE/ovmf-no-net-ffs.txt EVIDENCE/patched-source-before.json EVIDENCE/patched-source-after.json > EVIDENCE/inventory-verification.json
```

The actual decompressed FFS inventory has 126 named modules versus the official
127. Only VirtioNetDxe and its GUID a92cdb4b-82f1-4e0b-a516-8a655d371524 disappear;
there is also one fewer padding file. No new module GUID appears. No VirtioInput,
SMM or CSM module is present. This checks the final compressed image, not merely
the source FDF or the build directory. Source manifests and independent fresh
archive re-extraction establish the single-file source delta. Detailed binding
sources and guards are retained under `evidence/`.

## Required parent qualifications

The new CODE pin is not interchangeable with the old launch proof. A new contract
must cover this exact CODE, pristine fresh VARS, complete frozen emulator/ROM set,
closed generated read-only FAT and fixed Limine boot configuration, with no
external boot/media/EFI loads, user boot intervention or later device mutation.

**Disable the NIC option ROM explicitly.** The pinned QEMU source defaults
virtio-net-pci to `efi-virtio.rom`; omitting VirtioNetDxe is insufficient if that
EFI ROM can bind the device. Parent must review and enforce an empty NIC romfile
(e.g. `romfile=""`) with no override/alternative NIC, PXE or external EFI driver.
The other included network stack modules can operate on an SNP supplied by an
external ROM, so fresh VARS alone does not close this path.

Transport binding still enables BME/decode. Nothing here clears or proves BME
quiescence. The parent needs a distinct authenticated never-initialized-queues
premise plus the bounded reset/status/BME handoff, before native admission. The
old input-only proof must not silently authorize the new requester.
