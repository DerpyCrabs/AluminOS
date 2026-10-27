# Pinned AAVMF without VirtioNetDxe

Built on Spark3 only, from exact Ubuntu edk2 2024.02-2ubuntu0.10 archives.
This new firmware pin enables parent review of an idle-input/network premise;
it is not native admission, ARM display/browser or whole-platform acceptance.

`pins.json` records source and artifact hashes. CODE and pristine VARS are retained
in `evidence/artifacts/`, each 67,108,864 bytes (Debian's 64 MiB truncation).
CODE SHA256: `edc5918cad7caa122afc3d35867a4ffd4b2dcd7f44a6122433315bfa17dbd943`.
VARS SHA256: `b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f`.
VARS is byte-identical to the installed pristine Ubuntu image, with no boot use.

## Source and build

Retained run root: `spark-3:/home/crab/Projects/AluminOS-runs/aavmf-no-net/`.
`provenance/` contains the three pinned archives copied from the original
`spark-2:/home/crab/Projects/AluminOS-runs/ovmf-no-net-0044/provenance/`.
`source/` is a new extraction plus the complete enabled Debian patch series;
no old source was mutated. `prepare.py` adapts the existing hash-verifying
preparer's host guard to Spark3. Hash verification is not fresh OpenPGP validation.

The exact full source baseline manifest matches the prior independently established
`bf5fe2a8d9088b4e3b9e36ae40b2dc555d10bbc8080ad5a6c0d020f2f663e8ec`.
Only `ArmVirtPkg/ArmVirtQemuFvMain.fdf.inc` changes: remove its single VirtioNet
INF line preserving CRLF. DSC, modern transport and module implementations remain
unchanged. `inspect.py` verifies every baseline source file after compilation:
zero unexpected changes. Build-generated files are outside that source comparison.
The exact source remains remotely; manifests, patch, selected source, tools and
logs are retained locally in `evidence/`.

Rebuild on Spark3 with a new nonexistent SOURCE and empty existing EVIDENCE:

```sh
python3 prepare.py PROVENANCE SOURCE > EVIDENCE/prepare.log 2>&1
bash build-no-net.sh SOURCE EVIDENCE > EVIDENCE/session.log 2>&1
```

The script follows `debian/rules` normal AAVMF_COMMON_FLAGS: AARCH64 RELEASE,
GCC5, CC measurement, HTTP boot, IPv6, TLS, TPM2, TPM2_CONFIG and Cavium 27456
erratum. Ubuntu vendor/version/date PCDs and SOURCE_DATE_EPOCH=1790178028 are
preserved. It builds the Debian-required GccLto shim. No Secure Boot option is
added. Native BaseTools and firmware compilation each use at most eight jobs;
no test suite or local build was run. Final firmware build took 40 seconds.
The first wrapper attempts failed before compilation on whitespace matching and
a package query; both failure logs remain retained.

## Actual image inventory and binding

Pinned isolated parser: uefi_firmware 1.16 plus future 1.0.0.
`evidence/official-ffs.txt` parses installed official CODE (SHA256
545e2eda871a00dba51c0df48a34829fe3b0de6ec10ea760c75f1fc1c6a29dc5).
`evidence/aavmf-no-net-ffs.txt` parses emitted compressed CODE. Named modules
106 → 105, with only VirtioNetDxe removed. The nonpadding FFS GUID delta is exactly
`a92cdb4b-82f1-4e0b-a516-8a655d371524`, with none added. No VirtioInput consumer
exists. Virtio10, legacy PCI/MMIO transport, block, SCSI, RNG, serial, fs and GPU
remain. Presence of VirtioNet build products is expected: DSC still builds it.

Remaining consumers guard subsystem IDs 2/8/4/3/26/16 respectively (block line 670,
SCSI 1295, RNG 496, serial 509, fs DriverBinding 50, GPU DriverBinding 633).
None accepts net 1 or input 18. ARM uses PlatformBootManagerLibLight/PlatformBm.c;
its virtio visitors select RNG 4 and console 3. Retained source files and full
protocol-INF scan support review of these paths.

Virtio10BindingSupported accepts modern 0x1040..0x107f. BindingStart maps device
ID minus 0x1040 into subsystem ID, parses capabilities, enables BME and decode,
and installs the transport protocol without configuring queues. Thus modern
input/net can have BME enabled with never-initialized queues. This is the intended
premise for authenticated idle reset admission; BME must still be cleared and
verified by the parent after its bounded reset. This firmware does not bypass it.

## Boot and closed-platform obligations

Block boot deliberately initializes queues. `VirtioBlkExitBoot` (VirtioBlk.c:1033)
is registered for ExitBootServices at lines 1115–1121 and writes device status
zero at line 1049. Its comment explains that reset makes the hypervisor forget
the ring before boot-services memory may be reused. The callback itself neither
polls completion nor clears BME; any stronger synchronous-reset conclusion must
come from the parent's exact QEMU source/launch proof, not a generic hardware
claim. This block path is distinct from never-initialized input/net queues.

The parent must authenticate these new CODE bytes, fresh pristine VARS, frozen
QEMU/ROM set, exact Limine boot image/configuration and freshly generated closed
read-only FAT. Forbid external EFI drivers/media, firmware boot-key intervention,
mutable retained VARS and later topology changes. Keep the reviewed bootloader's
absence of input/net queue initialization in scope. Explicit empty NIC romfile
and no external option-ROM search/override are required before network admission:
removing flash VirtioNet does not exclude an EFI SNP driver supplied by a ROM.
NetworkPkg remains and can consume an externally supplied SNP. ARM ramfb and a
private empty QEMU ROM directory narrow the parent's closed launch, but the
firmware artifact alone cannot authenticate those conditions.

No harness, kernel, launch contract or existing firmware file was changed here.
Parent owns requester-specific proof, reset/BME handoff and actual guest acceptance.
