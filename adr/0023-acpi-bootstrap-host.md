# ADR0023: Native bootstrap ACPI Host and explicit shared FACS lifetime

Status: accepted for the finite native Host/FACS/namespace/root-ECAM tranche on both targets. SCI event delivery and general scheduling remain separate.
Date: 2026-10-26. Depends on ADR0012, ADR0021 and the retained Runtime. ADR0025
owns the shared-firmware boot-manifest split; this ADR does not relax alias rules.

## Frozen integration API

`kernel/src/acpi_host.rs` provides `BootstrapHost`, `Config`, `Span`, `Sci` and
`InitError`. Its construction signature is:

```rust
unsafe BootstrapHost::new(
    heap: &'static BootstrapHeap,
    active: &'static mut Active,
    runtime: &'static mut Runtime,
    acpi: &Acpi,
    config: Config,
) -> Result<BootstrapHost, InitError>;

pub struct Config {
    pub entries: &'static [&'static limine::memmap::Entry],
    pub shared_firmware: Option<aluminos_acpi::SharedFirmware>,
    pub image: boot_memory::Image,
    pub aperture: aluminos_memory::VirtRange,
    pub mmio: &'static [Span],
    pub excluded_devices: &'static [Span],
    pub ports: &'static [Span],
    pub excluded_ports: &'static [Span],
}
```

`Span::new(start, bytes)` checks nonempty/overflow and exposes numeric `start()`
and `bytes()`. No span by itself authorizes physical access. Unsafe construction
requires authenticated allowlists, a reserved unused VA aperture, ALL boot RAM
entries (even unmapped RAM), correct image/firmware ownership and complete
existing device/port exclusions. Include Runtime controller ranges, UART,
framebuffer, PIC and every other native claim. Parent's `acpi_resources` extracts
fixed PM/GPE/SMI resources; Host does not duplicate that decoder or guess ports.
Unknown/unclaimed hardware is denied. Parent supplies validated page envelopes
for MMIO, not just register bytes. MCFG supplies ECAM extents independently of AML.

Retain/leak the initialized heap, Active, Runtime and Host. Runtime/Active must
be the same permanent tested owners, inaccessible to any other mutable user;
no live display borrow is allowed. Config slices and the original firmware RAM
remain permanent. The constructor copies MCFG and retained region descriptions,
so `&Acpi` does not survive construction and does not prevent namespace transition.
A consumed capability is not reclaimed or made claimable again on failure.

Suggested parent order (not implementation in this task):

1. Early checked Acpi initialization. Build a temporary list from authentic
   `MEMMAP_ACPI_NVS` entries only. Acquire `shared = unsafe {
   acpi.claim_shared_firmware(&nvs)? }` before takeover.
2. Convert `acpi.shared_firmware_pages()` to `Option<PhysRange>` using
   `physical_start()` and `byte_length()`. Pass it to
   `prepare_with_shared_firmware`; all other firmware stays RO. Retain the token.
3. Complete takeover, initialize the heap, initialize Runtime through the accepted
   controller/clock tests. Gather Runtime exclusions before lending it permanently.
   Draw/drop the initial display borrow before transferring Active to the Host.
4. Construct Config with `shared_firmware: shared`, build/leak Host, and
   `unsafe { aluminos_acpi::host::install(host)? }`. Then
   `unsafe { host.enable_interrupts()? }`, with no mask token/critical section.
5. `unsafe { acpi.start_interpreter()? }`; parent verifies namespace/root evidence.
   Foreground repeatedly calls `host.dispatch()?`. Host waits and work completion
   also dispatch. No guest success is inferred from construction or link evidence.

Heap allocation outside Host still requires the bootstrap heap's own masking/
non-reentrancy contract. Host masks around its heap operations; it does not
silently authorize all other global allocator users with IRQs enabled.

## Real native services and synchronization proof

All Host methods have real implementations. Allocation uses the initialized
BootstrapHeap with 16-byte alignment and exact sized Layout release. A live
allocation ledger rejects mismatched and duplicate frees. Its numeric pointer/size
records live in a Vec owned by the permanent Host. Before allocating client bytes,
Host fallibly reserves metadata under the actual Runtime interrupt mask; recording
then cannot allocate. Removal validates the exact pair and retains metadata capacity.
The supplied heap must also be the initialized global allocator used by this Vec.
Sole-thread admission covers metadata access; no ISR allocation or reentrant use
is authorized. The 8 MiB shared heap remains finite, and metadata/client exhaustion
returns a real error. The first allocation failure snapshot retains its reason,
request, live record count, metadata capacity and contemporaneous heap usage.

The former fixed 2,048-entry ledger was measured exhausting during valid DSDT
loading with only 227,168 of 8,388,608 heap bytes used (32-byte failed request).
This left a partial PCI0 namespace without _CRS; neither missing resources nor
upstream failures are converted to success. The owned growable ledger removes
that artificial ceiling without choosing a larger fixed limit.

The permanent mapping cache has 128 entries; leases, PCI handles, port claims,
semaphores, spinlocks and work slots are bounded at 256 each. There are 64 affine
IRQ mask tokens and 64 MCFG allocation slots. Exhaustion returns real errors.
Mapping reuses only a containing existing span with identical Device attributes;
partially overlapping extensions fail. Every new mapped page must be wholly
inside an authorized MMIO/ECAM resource and outside ALL RAM, retained firmware,
image and existing device exclusions. Runtime::extend_mapping owns publication
and vector masking/restoration. A failure poisons the Host; continuing with an
uncertain Active is forbidden. `unmap` releases one exact pointer/length lease;
page mappings and table pages remain reserved, including after the last lease.
There is **no physical reclamation claim**.

PCI open uses the shared MCFG decoder and its actual segment/bus allocations,
then maps exactly one configuration page. Reads/writes use exact-width volatile
operations plus the production architecture OrderingBackend barriers. Bounds and
alignment are checked; absent hardware reads are actual ECAM reads, never a
fabricated constant. This bootstrap authorization does not claim `_CRS` BAR or
DMA authority. SystemIO uses exclusive authenticated PortRange claims; overlaps
with retained/native claims or another live Host range fail. ARM SystemIO fails
with the runtime's Unsupported result.

Host is `Sync` only under its unsafe permanent **sole CPU/bootstrap execution
thread** contract. Runtime/Active are kept inside UnsafeCell State. Atomic
Acquire/Release admission grants a single mutable State borrow; competing or
reentrant access fails rather than spinning with an aliased borrow. Assembly
IRQs never touch Host/heap state, only the existing atomic delivery counters.
No C callback is invoked while admission/State is held. There is no scheduler,
SMP, migration, independent thread or ISR allocation support. The thread ID is
the stable address of a retained bootstrap-thread anchor, used by normal and
cooperatively nested callbacks running on that same real thread.

Spinlocks disable local delivery with a real affine Runtime mask and retain the
non-Copy mask in a private LIFO registry. Exported usize values are never-reused
registry IDs, not forged CPU flags. Recursive lock acquisition, stale tokens,
unbalanced unlock or out-of-order restore fail-stop. Semaphores track real units
and active waiters; successful waits consume one unit, signals add one with
checked overflow, and free while waiting is rejected. Poll never claims success
without a unit. Timed waits use real Runtime nanoseconds; infinite waits do not
invent a timeout. Sleep/waits cooperatively dispatch IRQ/work without any State
borrow. Self-deadlocks or unsignalled infinite waits can remain blocked: no fake
scheduler/wakeup is claimed. Blocking progress from atomic/IRQ context is denied.
`stall_us` busy-waits on the actual monotonic counter without dispatch. Sleep is
polling delay with real work progress, not a thread suspension or power claim.

SCI request comes from validated FADT; MADT overrides determine actual GSI,
trigger and polarity (conforming SCI defaults are level/low). Only that discovered
request is accepted. Runtime retains the binding even after unregister, so route
storage is never reclaimed underneath assembly. A callback runs only after the
actual binding counter changes. Foreground masks the source and local delivery,
marks in-flight, releases State, invokes the handler, reacquires State and then
unmasks only a handled source. No guessed SCI invocation or direct C ISR entry.
Unregister masks, rejects self-join, clears the callback only when no foreground
invocation is running, and consumes its registration ID. Completion drains IRQ
before transitive work. The production allocation-free WorkQueue reserves all
scheduling capacity ahead of time; dequeue occurs before callback invocation,
allowing self-free/reschedule. Both work kinds run on the actual boot CPU.

## Explicit shared FACS capability

`firmware/acpi/src/shared.rs` supplies:

```rust
unsafe Acpi::claim_shared_firmware(
    &mut self,
    validated_nvs: &[AcpiMemoryRegion],
) -> Result<Option<SharedFirmware>, Error>;
Acpi::shared_firmware_pages(&self) -> Option<SharedFirmwarePages>;
SharedFirmware::pages(&self) -> SharedFirmwarePages;
```

The descriptor has private fields and getters `physical_start`, `byte_length`
(whole rounded pages), `facs_physical`, `facs_byte_length`, and `hhdm_offset`.
`SharedFirmware` is a unique non-Clone token; its numeric descriptor is Copy but
cannot be constructed from bare integers. Acquisition is once, including on
failure, and forbidden after interpreter transition begins. There are no FACS
`&[u8]`, `&mut [u8]` or typed references in the API. Only the fixed signature/
length scalars are copied with raw reads; shared global-lock/waking words remain
raw hardware-shared RAM.

`shared_firmware_address` validates the FADT and follows pinned tables.c's
**legacy-first** rule: nonzero 32-bit firmware_ctrl overrides x_firmware_ctrl.
Hardware-reduced firmware returns None. Acquisition validates 64-byte physical
alignment, FACS signature, at least 64 bytes, checked end/page rounding, complete
retained NVS coverage of every page, and original mapped backing. NVS provenance
is the unsafe caller obligation; reclaimable/Reserved entries cannot be relabeled.
No checksum is applied to FACS because it is not an SDT.

Every shared page is checked for overlap with all installed immutable tables via
pinned `uacpi_for_each_table`, including nested DSDT and otherwise unreferenced
SSDTs. RSDP and both nonzero RSDT/XSDT extents are checked separately because they
are outside that metadata array. Invalid unused root extents fail conservatively.
Whole-page overlap fails even when the FACS bytes themselves do not overlap.
Parent's manifest split rejects image/nonfirmware/partial backing independently.
Other firmware reservations and immutable table borrows are unchanged.

Host accepts a selected FACS only when Config consumes the matching early token,
its descriptor equals Acpi's stored descriptor and selected address, and
`Active::contains_normal_ram` attests actual RW/NX Normal HHDM coverage of every
shared page. Metadata alone, wrong HHDM, missing capability or RO backing fails.
The token stays in the permanent Host; native memory writes are authorized only
inside the exact FACS span, not the entire rounded page. Direct pinned global-lock
atomics also use that same authentic writable mapping. All remaining firmware
memory writes are denied. No writable RO alias and no manifest-policy relaxation.

Upstream `mutex.c` uses atomic compare-exchange directly on FACS.global_lock;
Host::memory_write is not an interception mechanism for those writes. The FACS
is installed by full initialization after early descriptor promotion. A read-only
mapping therefore cannot be disguised as support or fixed by an RW alias.

Retained q35 serial evidence reports a 244-byte FADT, but does not contain its
firmware_ctrl fields, the FACS bytes or a physical RAM dump. No runtime FACS
address is claimed. Source corroboration: QEMU v8.2.2 builds a 64-byte FACS first
in its table blob, followed immediately by DSDT, with 64-byte alignment; firmware
placement/relocation must still be checked. In particular, the raw generated
blob does NOT prove page isolation. The parent's actual retained OVMF tables
and the new overlap validator decide whether the pages are acceptable.
[QEMU pinned generator](https://github.com/qemu/qemu/blob/v8.2.2/hw/i386/acpi-build.c#L318-L330)
[table layout](https://github.com/qemu/qemu/blob/v8.2.2/hw/i386/acpi-build.c#L2322-L2349).

## Verification boundaries

Only isolated Spark3 `/home/crab/acpi-host-adr0023`, maximum eight jobs. No guests,
agents or commits. The Host helper test first failed on the missing production
file. Five production-helper tests now cover extents/page exclusions, stable
handle generations, affine LIFO masks, real semaphore units/waiter lifetime,
reserved self-free/transitive FIFO work, SCI routing and FACS rejection without
capability. Legacy-first regression was observed red (wrong extended address)
then green against the corrected shared selector.

The FACS API fixture was red on missing methods, then green in 14 isolated
processes: valid/legacy-first/absent/reduced, malformed signature/length/oversize,
missing/partial NVS and page collisions with SSDT, nested DSDT, XSDT, RSDT, RSDP.
No AML, MMIO or FACS global-lock write executes in these tests.

Temporary runner-only module wiring compiles and links the real Host constructor,
all Host methods through its vtable, dispatch, Runtime and production architecture
barriers into both freestanding kernels. Function pointers force retention;
black-boxing a zero-sized function item alone is insufficient. No checked-in
main/mod/arch/policy/boot-memory edit was made by this implementation. Parent owns
actual FACS mapping inspection, namespace/PCI-root guests and hardware acceptance.

Pre-diagnostic source-policy counts (historical), using the repository's comment/literal masker on
Spark3: `kernel/src/acpi_host.rs` 33; architecture Host tests 0;
`firmware/acpi/src/shared.rs` 11; shared-firmware fixtures 3. Existing
`firmware/acpi/src/lib.rs` remains 26 and `src/pci.rs` remains 6. Parent owns the
reviewed ledger update. Host SHA-256:
`87b08bee4a147f2efd9b4950afb123b8c8f9f19d79e58e14d306e4b0efff8e2f`;
shared-capability SHA-256:
`aebd209447b5ffb28c6e1ea3eda093e05d10a72a7b1272a464acb69e564875e0`.
Both linked ELFs have zero unresolved symbols; constructor, all Host vtable
methods, dispatch, `Acpi::claim_shared_firmware` and the C metadata checker were
verified retained with llvm-nm. Evidence files in the isolated runner are
`host-tests.log`, `facs-red.log`, `facs-green.log`, `legacy-red.log`,
`legacy-green.log`, `arm-link.log`, and `x86-link.log`. New tests plus relevant
changed paths were checked; unchanged old fixture matrices were not rerun.

Growable-ledger verification on isolated Spark3 `/home/crab/acpi-host-adr0023`:
`ledger-red.log` fails at the former 2,048-entry limit; `ledger-green.log` passes
with 4,097 simultaneous records, exact-size and duplicate-free rejection, overflow
reservation failure preserving records/capacity, and capacity reuse after removal.
`ledger-arm-link.log` and `ledger-x86-link.log` both link the production Host through
temporary runner-only wiring. No guest was run by this implementation. Current
Host unsafe count is 29, Host test count 0; parent owns policy registration.
Current Host SHA-256:
`04b036ef70d47b728aef176a5120d626361d50cd287f1a7cf66a714ff5585727`.

Scoped acceptance: [native ACPI review](../audits/2026-10-26-native-acpi-acceptance.md).
Earlier pending statements describe the recorded implementation stages; the audit
and runtime record delimit the accepted final scope.
