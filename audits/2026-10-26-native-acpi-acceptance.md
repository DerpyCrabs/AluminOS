# Scoped native ACPI and persistent Runtime acceptance

2026-10-26 — **Approved for this tranche on aarch64/KVM and x86-64/TCG. No remaining scoped blocker.** The completed 10-case matrix on each target closes the initially pending compatibility gate. This accepts the persistent Runtime bootstrap integration, native full-uACPI initialization/namespace path, authenticated FACS backing, and namespace-derived root windows with actual ECAM reads. It does not accept the whole project goal.

Only this audit was written. No builds, tests, policy-suite runs, VMs, agents, commits or implementation edits were performed. Evidence was read locally and over SSH. Existing runtime-guard, runtime-smoke and native-acpi source audits are the baseline; this independent review inspected the subsequent diagnostics and allocation-ledger changes. Unsafe counts used only the existing comment/literal masking function, not execution of the policy checker.

## Source decision and resolved budgets

- `kernel/src/acpi_host.rs:108` replaces the fixed ledger with owned `Vec<(usize, usize)>` metadata. `try_reserve` at line 112 returns NoMemory on reservation failure. Allocation at line 803 holds Host admission, rejects IRQ callbacks, masks locally, reserves metadata before acquiring client memory, then records the exact pointer and requested size. Recording cannot grow after successful reservation. Every ordinary error restores the mask. Metadata uses the initialized global heap under the documented sole-thread/no-reentrant-heap contract (`:397`); it does not recurse through Host allocation. `:118` and `:837` retain exact pointer/size matching, reject invalid/double frees, and retain ledger capacity. This removes the measured record limit without weakening allocation ownership.
- `tests/architecture/src/acpi_host_tests.rs:146` exercises 4097 entries, mismatched/unknown/double frees, failed `usize::MAX` reservation without state loss, and reuse. Read saved Spark3 `/home/crab/acpi-host-adr0023/ledger-red.log` (failure at the old capacity), `ledger-green.log` (one focused test passes), and both `ledger-{arm,x86}-link.log` (successful dev builds). These are focused helper/link evidence, not substitutes for the integrated guests.
- `firmware/acpi/runtime.c:94` and `firmware/acpi/src/pci.rs:10` implement a numeric typed diagnostic with an eight-byte checked C/Rust ABI; no namespace pointer escapes. Status propagation remains intact (`runtime.c:118`, `:196`; `pci.rs:208`). `_CRS` remains required (`runtime.c:124`); existing optional `_SEG`, `_BBN`, inherited `_CCA` and absent `_DMA` handling is not expanded into a fallback.
- `firmware/acpi/bridge.c:35` bounds retained warning/error bytes to 4096 and serializes append/copy with an atomic lock. Neither locked path allocates or calls back; assembly IRQs cannot enter it under the retained contract. `firmware/acpi/src/lib.rs:590` passes an exclusively borrowed output buffer and exact capacity; C never retains it. Empty copies are safe. `firmware/acpi/tests/mock_host.rs:170` covers severity filtering, bounded short copies and the adjacent sentinel, and zero-length copies.
- `kernel/src/acpi_guest.rs:58` preserves distinct startup/root errors and snapshots the first allocation failure. `kernel/src/main.rs:423` prints the diagnostic and still emits TEST FAIL/exits failed. Diagnostics introduce no success fallback. The original measured 2048-record failure with only 227168/8388608 heap bytes used, intermediate failures, and separately recorded running-wrapper edit error remain preserved in `audits/2026-10-26-acpi-runtime.md`.
- Current exact observed/registered unsafe ceilings match: lib **28**, mock_host **25**, native Host **29**, Host tests **0**, main **28**, acpi_guest **2**. The prior missing integration entries are present in `unsafe_budget.toml:104–121`, including Runtime, smoke and shared-FACS entries. This review approves the changed exact ceilings; no spare allowance or unrelated CXX/PCI/DMA budget is approved. Both initial display aggregates retain successful source-policy output (ARM `session.log:400`) and `host-result.txt:1` = `Ok(())`.

## Ownership and guest meaning

The prior native ownership/admission, mapping/port exclusions, permanent owners and callback checks remain the acceptance contracts. `kernel/src/acpi_host.rs:425–443` requires the unique selected FACS owner to match Acpi's selection, pages and HHDM, then calls the actual Active coverage check. `arch/x86_64/memory.rs:50` checks the retained inspected table owner for Normal RAM coverage. Successful Host construction therefore establishes actual RW/NX Normal backing, beyond the printed boot-map claim. The x86 guest claims FACS `0x1fbdd000` within the unique `0x1000` page envelope. This accepts backing/ownership, not a separately demonstrated FACS lock mutation or SCI interrupt.

`firmware/acpi/runtime.c:12–19` calls full initialize, namespace load and namespace initialize. `kernel/src/acpi_guest.rs:61–75` then requires nonempty roots, memory/bus windows, validated MCFG addressing, an actual native PCI read, and a nonzero/non-ffff vendor. The handle closes even on read error. The marker at `kernel/src/main.rs:436` follows these checks. Thus accepted markers are execution evidence for that full initialization path and actual root resources/ECAM, not a claim that every possible AML method or device was exercised.

`kernel/src/runtime_smoke.rs:109` checks actual volatile alias/HHDM readback; the previously reviewed masked/enabled probe at `:164` and `:186` requires retained counters 2, then deliveries 3 and 4, and unchanged roots. The successful guest markers are tied to this exact source.

## Initial display provenance

Local evidence roots (case files below are relative to these):

- ARM: `target/remote-evidence/spark-3/acpi.TZlHA9q2/logs/run-1793034485257670155-952062/aarch64-display-1793034496981889720-952062`.
- x86: `target/remote-evidence/spark-2/acpi.RJOYUTBn/logs/run-1793034487558903107-556660/x86_64-display-1793034499728089184-556660`.

Both source manifests hash to `8308267805d01b127e219cee264f9f1cedd00b58381e46d7f36451672aa3035e`. Independently compared 240 manifest-listed files across firmware/acpi (including vendor), kernel, architecture, architecture tests, scripts, xtask main, Cargo manifests/lock and unsafe budget against the current checkout: no mismatch on either target. Retained remote Host source hashes also match `04b036ef70d47b728aef176a5120d626361d50cd287f1a7cf66a714ff5585727`.

Read-only remote hashing of each actual `build/<arch>/display/fat/kernel` matches `image.sha256:1`: ARM `bce26bfcf9713bc32b32788958d2c40c017a93835adb92b0d3f4d8fdc62d802a`; x86 `0e1b2cc95eb9c6a2d489dc049344179da09eea60f079df91eee65d488e11ab98`. `file` identifies the corresponding statically linked, unstripped AArch64/x86-64 ELF. `command.txt:1` names those retained FAT images. x86's retained QEMU binary independently hashes to its recorded `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`; version/QMP identity is 8.2.2. ARM uses system QEMU 8.2.2 Debian `1:8.2.2+ds-0ubuntu1.18`, identified by command/version/QMP, not a retained ARM executable digest. Firmware and boot-image digests are retained alongside each case. No stronger ARM binary-retention claim is made.

ARM serial lines 30–34 and x86 lines 55–59 show masked=2, first=3, second=4, two aliases, unchanged roots, namespace roots=1, bus-windows=1, pci-reads=1, and final PASS. ARM has two memory windows and x86 four. Both observe at least 20 ms masked. Both `result.txt:3–7` record exit 0, no timeout, checked screenshot, acknowledged host-QMP quit and Ok(Pass). These display shutdowns are host-driven, not guest shutdown proof.

## Completed compatibility matrix

Final run roots:

- ARM: `target/remote-evidence/spark-3/acpi.2HE7UsHr/logs/run-1793034629426288559-982485`.
- x86: `target/remote-evidence/spark-2/acpi.RQBORfxr/logs/run-1793034630767598646-588261`.

Each contains exactly ten case `result.txt` files: pass, fail, component-fatal, capacity, malformed-table, write-text, write-rodata, execute-data, retired-alias and display. Independently inspected all twenty results and relevant raw serial lines. Every outcome matches its declared expectation, with no timeout or rejected lifecycle event. Both aggregate `host-result.txt:1` are Ok(()); the parent reports aggregate process exit 0, consistent with the retained completed sessions. All twenty case manifests match the same 240 scoped source entries from the accepted initial displays.

The deliberate-fail and destructor/component-fatal cases correctly remain Ok(Fail), not reclassified successes. ARM reports guest-shutdown with process exit 0; x86 reports debug exit 35 for these two failures and 33 for successful non-display cases. The normal pass and deliberate-fail logs both reach the genuine Runtime/namespace checks before their intended terminal result. Component-fatal logs retain the panic/destructor failure path and final FAIL.

For capacity and malformed-table, ARM serial lines 17–20 and x86 lines 43–46 record one injection, rejection at build/verify respectively, unchanged pre-takeover roots and zero activation calls. For write-text, write-rodata, execute-data and retired-alias, ARM lines 21–24 and x86 lines 47–50 record the expected fault PC/address/status, exactly one fault and restored=1, then PASS. Thus the six memory negatives per architecture retain their intended semantics.

Final display cases are `aarch64-display-1793034782485894760-982485` and `x86_64-display-1793034783172913436-588261`. Their serial lines 30/32/34 and 55/57/59 again establish Runtime, actual namespace/root ECAM evidence and PASS. X86 line 42 retains the FACS claim. Both QMP transcripts retain acknowledged screendump followed by acknowledged quit and host-qmp-quit shutdown. Independently hashed all four inspected display PPMs (initial pair and final matrix pair): each is `e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`, identical to the image visually inspected in `audits/2026-10-26-display-final.md:18`. No new visual inspection or new UI claim is made.

## Scope limits

Acceptance is for the stated permanent sole-CPU/bootstrap-thread model and these finite compatibility/display runs. It does not establish sustained foreground Host dispatch, actual SCI delivery, SMP/scheduler safety, keyboard/browser behavior, DMA operation, performance, or the whole goal. Unintegrated CXX, PCI inventory, DMA and interaction-crate work is explicitly excluded from this approval and its projection. Existing optional-resource rules and pinned vendor behavior are not relaxed. There are no remaining blockers within the reviewed tranche.
