# Bootstrap code audit — 2026-10-26

Independent code review; no implementation changes. Line references refreshed after the parent's rustfmt. Scope: kernel, both architecture/board backends, serial, uACPI bridge and vendor patch, xtask and execution scripts. Policy documents and unfinished architecture lint are deliberately not acceptance criteria here. This report does not certify M0 or the full goal.

## Blocking findings

### B1 — x86 entry violates the System V stack alignment contract

Evidence: `arch/x86_64/mod.rs:7`, `arch/x86_64/mod.rs:8` enter `_start` and immediately execute `call kernel_main`; `kernel/src/main.rs:40` declares that destination `extern "C"`.

Limine enters using the System V ABI and pushes a dummy return address before transferring control. Consequently entry RSP is 8 modulo 16; another call without adjustment makes the Rust callee's entry RSP 0 modulo 16, instead of the required 8. This propagates incorrect alignment into subsequent Rust/C calls. General-register-only compilation can hide symptoms but does not repair the ABI. A successful current image is insufficient evidence against this defect.

Required correction: align RSP before calling Rust (or tail-jump while retaining the incoming ABI stack shape). Verify the actual entry/callee stack congruence and rerun the x86 pass/fail images after correction.

Source: [pinned Limine protocol, General Notes and x86 machine state](https://github.com/Limine-Bootloader/limine-protocol/blob/3a0526b700e356f0eac1b71a77697b3fd1c707a3/PROTOCOL.md#machine-state-at-entry).

### B2 — malformed SPCR can map and overwrite owned RAM as a UART

Evidence: `firmware/acpi/src/lib.rs:120` validates GAS encoding but not device ownership; `board/qemu-virt/mod.rs:9` checks UART type, GAS shape and alignment, then `board/qemu-virt/mod.rs:18` maps the address. `arch/aarch64/mod.rs:41` checks only alignment and the 48-bit bound; `arch/aarch64/mod.rs:59` installs a writable Device descriptor. `drivers/serial/src/lib.rs:40` reads purported status and `drivers/serial/src/lib.rs:31` writes the first register. `kernel/src/main.rs:84` supplies image offsets but no memory-map exclusion information to the board.

Conceptual malformed input: a checksum-valid PL011 SPCR with 32-bit SystemMemory GAS pointing to a page of kernel, stack, table or ACPI RAM. All current checks accept it. If bit 5 at offset 0x18 is clear (for example in a zero-filled page), console output overwrites RAM. On ARM this also creates incompatible Normal/Device aliases. uACPI checksum validation does not establish that a device owns that physical page. The ACPI table allowlist protects table dereferences, not this later MMIO mapping.

Required correction: before mapping, reject the complete device page when it overlaps any known RAM/image/bootloader/ACPI/framebuffer allocation; establish a board-owned device resource rather than treating a syntactically valid descriptor as ownership. Add a pure host rejection test using a forged SPCR that points into each protected range, plus an accepted legitimate device case. This is a current unsafe boundary, not a demand for a future general allocator or driver framework. No malicious-firmware VM was run.

## Additional findings and design risks

### R1 — ARM exit evidence cannot distinguish shutdown from reset

Evidence: `xtask/src/lib.rs:54` accepts any exit code 0 after one result marker; `xtask/src/lib.rs:135` enables `-no-reboot`; `xtask/src/main.rs:191` passes only process status, serial and timeout into classification. `kernel/src/main.rs:102` emits the result before drain and board exit.

A reset after the marker can terminate QEMU under `-no-reboot` without proving PSCI SYSTEM_OFF completed. This is a verification gap, not evidence that the parent's ARM runs reset. Track the QEMU shutdown reason through QMP or equivalent and reject reset/crash/host-initiated quit. Keep the existing strict serial marker and timeout checks. A host classifier fixture should distinguish these termination reasons.

### R2 — the CI host-test path omits the firmware and serial regression suites

Evidence: `scripts/ci-matrix.sh:4` selects `remote.sh host-test`; `scripts/remote.sh:36` runs only `cargo test -p xtask`, followed by the SPCR Python test at line 37. The malformed-firmware matrix lives in `firmware/acpi/tests/discovery.rs:15`; serial tests live in `drivers/serial/src/lib.rs:66`.

Thus parser/mapper/C-patch or serial-polling regressions can evade this command while valid-firmware boot images still pass. Include both existing crate suites in the host-test path. This finding does not concern the concurrently unfinished architecture lint.

### R3 — saved evidence does not uniquely identify the booted kernel

Evidence: `xtask/src/main.rs:115` uses a fixed per-target/per-variant build directory, and `xtask/src/main.rs:121` overwrites its FAT kernel. `xtask/src/main.rs:162` saves firmware hashes and `xtask/src/main.rs:186` saves the command, but neither a kernel hash nor a source/build manifest is saved. `scripts/remote.sh:25` copies the working tree without Git metadata.

Remote invocations get separate directories, which helps isolation, but archived logs alone cannot establish which source bytes produced a particular image. Local concurrent invocations also share image paths. Save kernel/EFI/config hashes and source/toolchain provenance beside each result; use per-run immutable image directories or serialize local builds/boots. No incorrect existing result is inferred.

## Reviewed boundaries and non-findings

- The ARM UART leaf is 4 KiB with Device-nGnRnE and execute-never attributes (`arch/aarch64/mod.rs:58`). Table publication has DSB/TLBI/ISB (`arch/aarch64/mod.rs:67`); MMIO accesses include architectural barriers (`arch/aarch64/mod.rs:83`). The normal single-CPU, four-level bootstrap path shows no missing publication barrier. Existing Limine block mappings are the explicitly deferred M1 replacement, not a new blocker here.
- ARM entry enables FP/SIMD before Rust (`arch/aarch64/mod.rs:13`) and rejects EL2 (`arch/aarch64/mod.rs:10`). That restriction matches the selected reference board; no general EL2 support is demanded.
- The C bridge returns the original mapped table and its original length (`firmware/acpi/bridge.c:55`), not uACPI's normalized fixed-size FADT copy. References remain retained. Rust rejects null/short/oversized results before constructing slices (`firmware/acpi/src/lib.rs:317`). No copied-FADT length/pointer mismatch found.
- The vendor patch rejects sub-header lengths and propagates installation errors (`firmware/acpi/vendor/uacpi/source/tables.c:808`, `firmware/acpi/vendor/uacpi/source/tables.c:863`). Mapping arithmetic and allowlist containment are checked (`firmware/acpi/src/lib.rs:185`). Checksums, missing tables, malformed entry lengths and capacity exhaustion are exercised by host fixtures. This is bounded fixture coverage, not exhaustive fuzzing.
- `MEMMAP_MAPPED_RESERVED` inclusion (`kernel/src/main.rs:56`) is justified by Limine revision 6's table-mapping contract; it is not equivalent to accepting arbitrary reserved/MMIO ranges. The caller still trusts the bootloader memory map and immutable retained table storage.
- Runtime instruction/port operations remain in arch/board. Driver register offsets describe device specifications, not architecture leakage. Host target selection and C compiler target flags are build orchestration. No native POSIX service API, daemon protocol, or serialization boundary was found in this bootstrap. `Serial` owns its register bus (`drivers/serial/src/lib.rs:19`); future resource ownership must strengthen B2 before reuse.
- Panic-abort, absent runtime components/SMP/timers, and no restart tests for nonexistent components are accepted bootstrap scope, not implementation findings.

## Verification performed

`cargo +stable test --locked -p aluminos-acpi -p aluminos-serial -p xtask` passed: 16 Rust test entries, including the discovery subprocess matrix. `python3 scripts/test-spcr.py` passed. Stable was used only for narrow host checks because the pinned nightly is not installed locally; this is not pinned-target build verification. No VM runs, remote execution, spark-1 access, source edits, or extra agents were used. Parent-reported ARM KVM results and concurrent x86 harness work were not represented as independent reviewer verification.

Disposition: resolve B1 and B2 before accepting the bootstrap's ABI and malformed-firmware safety boundaries. R1–R3 remain concrete verification/reproducibility work; this audit makes no milestone-completion claim.
