# aluminos-acpi

Freestanding `no_std` ACPI bootstrap using pinned official uACPI in
`UACPI_BAREBONES_MODE`. This is table discovery, **not an AML interpreter**.
See [INTERFACE.md](INTERFACE.md) for the board API and its unsafe memory contract.

The C bridge uses a 16 KiB aligned static table-metadata buffer and upstream's
inline descriptor storage. Clang compiles only tables, context, types, utilities,
and builtin string/formatting support. No malloc, locks, scheduler, interrupt,
PCI, or MMIO service callbacks are implemented or linked. Logging is deliberately
discarded before a console exists; errors are returned as Rust `Error` values.

`CLANG` and `LLVM_AR` can override the tool executables. Target selection is in
`build.rs`; Rust parsing and discovery contain no architecture dispatch.

## Verification (2026-10-26)

All runs used **spark-2**, in the isolated directory
`~/Projects/AluminOS-acpi-tests/firmware/acpi`. Spark-1 was not used.

```sh
cargo test
cargo build --target aarch64-unknown-none
cargo build --target x86_64-unknown-none
```

- Parser tests were written first and failed with unresolved public API imports
  before implementation. All six now pass.
- Mapper test covers valid unaligned RAM access, out-of-range UART MMIO, range
  crossings, null addresses, and physical/virtual arithmetic overflow.
- Full Rust/C/uACPI discovery matrix runs 14 isolated processes: valid SPCR,
  absent SPCR, each missing required table, invalid GAS, SPCR/RSDP/XSDT bad
  checksums, outside-RAM table pointer, malformed MADT/MCFG/table lengths, and
  static storage exhaustion. Every case also verifies one-shot initialization.
- The full discovery test first caught a missing utilities translation unit at
  link time, then reproduced upstream swallowing a bad SPCR checksum as a missing
  table. Both defects were fixed before the final passing run.
- Both freestanding target builds pass. `llvm-nm --undefined-only` on each C
  archive shows only internal uACPI references and the Rust mapper callback;
  there are no libc, allocation, AML-service, or device-I/O dependencies.
- Real firmware boot/serial output verification belongs to the parent's board
  and boot harness integration; it has not been claimed by this library task.

## Tradeoffs / pending independent review

- The minimal applied upstream patch and exact revision are documented in
  [vendor/README.md](vendor/README.md). Review error propagation and upstream
  compatibility on upgrades; this is not an unmodified upstream snapshot.
- Enabling fatal checksum/signature policy accesses pinned uACPI's internal
  runtime context because barebones mode lacks `initialize(flags)`.
- `init_with_regions` is preferred. The required two-integer `init` cannot prove
  memory-map validity; it remains unsafe under the explicit caller contract.
  Allowlist entries must already be mapped, immutable, retained ACPI RAM.
- Each mapped range must fit one allowlist entry; adjacent entries are not merged.
- Metadata capacity is bounded; exhaustion is an error. Initialization is
  deliberately one-shot even on failure. No runtime reset or AML transition.
- SPCR describes hardware, not authorization to access it. Boards must validate
  supported UART kind/GAS semantics and map device MMIO with correct attributes.
  There is no x86 COM1 or other hardcoded fallback when SPCR is absent.
- Parser checks cover lengths and safe byte extraction. MADT device-specific
  records and MCFG allocation semantics remain the consuming driver's concern.
