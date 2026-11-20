# aluminos-acpi

Freestanding `no_std` retained early tables plus the full pinned uACPI interpreter.
Early bootstrap remains heap-free and does not execute AML. The explicit runtime
transition requires a permanently installed native Host; no platform backend is
provided by this crate. See [INTERFACE.md](INTERFACE.md), [Host](src/host.rs),
[PCI extraction](src/pci.rs), and [ADR0021](../../adr/0021-acpi-native-host.md).

All pinned interpreter, resource and event sources are compiled. Local patches propagate table-installation and SystemMemory access errors to uACPI callers.
`CLANG`/`LLVM_AR` override the tool executables. Build target selection remains
in build.rs; generic firmware code contains no architecture dispatch or device
addresses. Earlier verification below records historical barebones evidence,
not the current callback surface.

## Full boundary verification (Spark3 only)

Isolated workspace `/home/crab/acpi-adr0021`, containing only this crate and a
minimal workspace manifest. No QEMU or interpreter/AML/MMIO execution in tests.
The failure-transition fixture enters only table migration and deliberately fails
its mutex before hardware initialization. Commands (maximum eight jobs):

```sh
cargo +nightly-2026-10-26 test -p aluminos-acpi --features host-fixtures --test host --test mock_host -j 8
cargo +nightly-2026-10-26 test -p aluminos-acpi --lib pci::tests -j 8
RUSTFLAGS="-C panic=abort -C relocation-model=static" cargo +nightly-2026-10-26 build -p aluminos-acpi --example freestanding_link --features link-evidence --target aarch64-unknown-none -j 8
RUSTFLAGS="-C panic=abort -C relocation-model=static -C code-model=kernel" cargo +nightly-2026-10-26 build -p aluminos-acpi --example freestanding_link --features link-evidence --target x86_64-unknown-none -j 8
```

The ELF example is link-only; never run it. It retains actual interpreter,
namespace, resource, event and callback symbols, with no unresolved symbols.
ABI fixture support is opt-in and excluded from normal builds. Its mock is a
test oracle, never a platform Host implementation. Missing Host errors, output
preservation, native allocation/IRQ/work lifetimes and bounded resource decoding
are checked, including exact dynamic mapping release and permanent early-map retention.
One existing SPCR bootstrap fixture was rerun because the C build mode changed;
unchanged parser/interrupt matrices were not rerun. New native/PCI APIs were red
before implementation. No successful
namespace boot, DMA domain or input guest acceptance is claimed.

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

## Ownership verification (2026-10-26)

Focused red/green validation ran only on **spark-2**, in the isolated checkout
`~/Projects/AluminOS-acpi-ownership/firmware/acpi`. New fixture tests first failed
against the old API (missing capacity bound/error and owner accessors), then passed.
The suite covers 17 subprocess scenarios, including region-capacity failure,
empty/overflowing regions, copied caller storage dropped before callback use,
repeated acquisition after success/failure, and the existing C metadata exhaustion
case. A unit test checks 16 KiB size, 16-byte alignment, stable storage/context
addresses across owner movement/drop and refusal to reacquire. Parser and mapper
tests remain passing. `cargo test` and both freestanding target builds pass.
These are library-only checks, not guest takeover or aggregate policy acceptance.
See INTERFACE.md for permanent reservations, retained C globals and unsafe sites.

## Interrupt resource decoding

`interrupts::Madt::parse(acpi.madt())` decodes numeric CPU/controller records
for both controller families. It validates the checksum and entire entry stream
before lending an iterator, rejects truncated recognized prefixes, accepts later
extension bytes, and preserves unknown records. It performs no MMIO, selects no
backend and grants no hardware access. Architecture consumers must still validate
topology, supported controller versions, reserved flag semantics and exclusive
resource ownership. Full AML support remains separate work.

Layouts follow [ACPI 6.5 §5.2.12](https://uefi.org/specs/ACPI/6.5/05_ACPI_Software_Programming_Model.html#multiple-apic-description-table-madt)
and the pinned uACPI `include/uacpi/acpi.h`. GICC decoding uses its base through
MPIDR, accommodating earlier firmware entries without reading optional trailing
SPE/TRBE fields. LAPIC address overrides are reported, not silently applied.

Focused evidence on spark-3, `/home/crab/Projects/AluminOS-runs/acpi-interrupts-01`:
`red.log` fails on the missing production module; `green.log` passes four tests
covering both families, malformed streams/checksums, and unknown/extended records.
`arm.log` and `x86.log` record freestanding library checks. No new controller has
been activated and no guest-runtime claim follows from these parser checks.

The early owner additionally retains optional `gtdt()` and `iort()` tables through
the same permanent uACPI references and RAM allowlist. Absence remains `None`.
GTDT's fixed timer fields are decoded by `interrupts::Gtdt`; flags remain raw
until the controller validates its supported interrupt binding. IORT is exposed
only as checksum-checked bytes with its 48-byte header; node graphs, requester-ID
translation and DMA-domain validation are not implemented here. The header follows
[Arm DEN0049 Table 3](https://documentation-service.arm.com/static/68c159178a337a2bc6645aea).

In the same isolated directory, `optional-red.log` fails on missing accessors;
`optional-green.log` passes the expanded 20-scenario discovery fixture, including
both absent and present optional tables and short-table rejection. `gtdt-red.log`
fails on the missing decoder; `gtdt-green.log` passes the focused offset/revision
test. `optional-arm.log` and `optional-x86.log` pass freestanding checks. The new
unsafe site (ceiling 22 → 23) groups only the two existing trusted table-finder
calls; no new raw-memory operation or mutable table reference is introduced.
Independent review and actual guest retention verification remain pending.
