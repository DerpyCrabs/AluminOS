# Bootstrap code review, round 2 — 2026-10-26

Independent review of **B1 and B2 only** against the current checkout. Read the
full GOAL.md (including its current override), ARCHITECTURE.md, HACKS.md,
audits/2026-10-26-bootstrap-code.md and
audits/2026-10-26-bootstrap-responses.md, plus the relevant implementation,
tests, interface contract and ADR-0004. No implementation edits, builds, tests,
VM launches, extra agents or spark-1 access were performed. Local work was
source inspection and writing this report; remote access only read existing
spark-2/spark-3 evidence.

**Disposition: B1 and B2 are resolved for the present single-CPU bootstrap.
No new blocking defect was found in these fixes.** This is not approval of M0,
the full goal, the proposed ADRs, or the concurrently owned R1/R3 and policy work.
R2 host-suite integration is outside this review round.

## B1 — resolved: actual x86 callee stack shape is correct

- `arch/x86_64/mod.rs:8` rounds RSP down to a 16-byte boundary before the CALL
  at line 9. CALL pushes eight bytes, so `checked_kernel_entry` observes RSP
  congruent to 8 modulo 16, as required at a System V callee entry.
- `arch/x86_64/mod.rs:14` reads that actual RSP before any compiler prologue.
  Lines 15–18 compare the low bits and produce a canonical 0/1 first argument
  in EDI. The JMP at line 19 does not push another return address or otherwise
  change RSP. Thus `kernel_main` receives both the correct stack shape and the
  `bool` argument its C ABI signature expects (`kernel/src/main.rs:40`).
- Rounding downward uses the supplied stack; this nonreturning entry does not
  need to preserve Limine's dummy return slot. The assembly halt loop also
  remains a valid fallback return destination. No extra stack adjustment is
  needed between the probe and Rust.
- The guest result depends on the probe at `kernel/src/main.rs:108`, and is
  emitted and passed to the board exit at lines 111–116. The ARM addition
  computes a canonical 0/1 from SP before BL (`arch/aarch64/mod.rs:16`), which
  does not change SP; it matches the new shared function signature.

Read the original saved `serial.log` and `result.txt` files on spark-2 under
`~/Projects/AluminOS-runs/run.YjvuSWJV/target/xtask/logs/`:

- `x86_64-Pass-1793006582242232320-3623305`: alignment false, TEST FAIL,
  exit 35, despite expected Pass.
- `x86_64-Pass-1793006646897240366-3636228`: alignment true, TEST PASS,
  exit 33.
- `x86_64-Fail-1793006651055601270-3636228`: alignment true, TEST FAIL,
  exit 35.

These corroborate the author's red/green account. The resolution rests also on
the entry-path instruction analysis above, not merely a boot succeeding.

## B2 — resolved: the console cannot map a known retained RAM page

`kernel/src/main.rs:88` supplies the entire Limine map through an iterator,
excluding only ordinary `MEMMAP_RESERVED` at line 91. This is independent of
the smaller ACPI table allowlist at lines 51–79. Consequently usable memory,
kernel image/static tables, bootloader allocations including stack storage,
ACPI reclaimable/NVS, framebuffer, mapped-reserved, bad memory and any other
non-Reserved type are protected. No fixed-capacity array truncates this device
exclusion list; there is no reclamation or concurrent allocator in this path.

`firmware/acpi/src/lib.rs:188` rejects non-SystemMemory, zero, unaligned and
out-of-48-bit bases. Lines 195–203 compute the complete 4KiB page and each
protected range using checked addition, then apply the half-open interval
overlap predicate. This rejects both containment directions and partial-page
overlap, not merely a UART base inside RAM. Zero-length ranges contain no
bytes; overflow fails closed. The highest aligned accepted 48-bit page ends
exactly at the 48-bit boundary and does not extend beyond it.

`board/qemu-virt/mod.rs:10` still checks PL011 and its GAS access shape. It
obtains the validated descriptor at line 19 before mapping at line 20 or
constructing the register bus at line 22. `SerialMmioPage` has a private field
and no public raw constructor (`firmware/acpi/src/lib.rs:173`); the mapper
consumes it (`arch/aarch64/mod.rs:40`). Inspection found no alternative console
call site bypassing this validation. The existing mapper's Device attributes
and publication barriers remain at `arch/aarch64/mod.rs:62` and line 72.
PL011 register accesses stay within the validated page
(`drivers/serial/src/lib.rs:31`, line 40 and line 41).

The descriptor is evidence of validation against the supplied ranges, **not an
unforgeable ownership capability**: a safe caller can supply an empty iterator
or validate the same address twice. This does not reopen B2 in the inspected
call path: the kernel supplies the complete exclusion set, the board is called
once, and mapping/register construction remain unsafe operations. Exclusive
use and device identity still depend on the board bootstrap and trusted
firmware/bootloader contract, as documented in
`firmware/acpi/INTERFACE.md:57` and `arch/aarch64/mod.rs:38`. Ordinary Reserved
space and holes can contain devices and are intentionally not rejected. This
fix does not authenticate a UART against arbitrary malicious firmware or make
the interface suitable for additional drivers/SMP; BOOT-STATIC still applies.

The regression at `firmware/acpi/tests/parsers.rs:100` creates checksum-valid
forged SPCRs targeting six protected ranges and requires rejection after
parsing. It also checks a legitimate device address (line 120), a single byte
at the end of its page (line 128), and protected-range overflow (line 137).
Those six ranges are generic numeric fixtures, not actual Limine-typed entries:
the kernel's type-selection integration was verified by source inspection,
not by that test. The reported host red/green run was not independently rerun
or independently recovered from a host-test log in this review.

Read the original `serial.log`, `result.txt` and `command.txt` on spark-3 under
`~/Projects/AluminOS/target/xtask/logs/`:

- `aarch64-Pass-1793006708076246664-87343`: alignment true, TEST PASS,
  exit 0, no timeout.
- `aarch64-Fail-1793006713906178408-87343`: alignment true, TEST FAIL,
  exit 0, no timeout.

Both recorded commands select KVM and one CPU. These demonstrate the saved
normal-device guest outcomes, not hostile-SPCR guest execution. The historical
logs do not independently establish immutable source-to-image provenance or
the ARM shutdown reason; those are the separately owned R3/R1 concerns and are
not declared resolved here. No passing test was repeated.
