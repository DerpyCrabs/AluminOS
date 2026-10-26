# aluminos-acpi bootstrap interface

This crate is freestanding, `no_std`, with heap-free early table access and an
explicit full-interpreter transition. Early initialization never executes AML or
accesses device registers. Full interpretation requires the native Host below.

```rust
let acpi = unsafe { aluminos_acpi::init_with_regions(rsdp_phys, hhdm_offset, &validated_regions)? };
let summary = acpi.summary();
// summary.spcr: Option<SerialPort>; absent SPCR (e.g. x86 OVMF) => None.
// SerialPort { kind: SerialKind, base: u64, address_space: AddressSpace,
//              register_bit_width: u8, register_bit_offset: u8, access_size: u8 }
// SerialKind::{Pl011, Ns16550, Ns16550Subset, Other(u8)}
// AddressSpace::{SystemMemory, SystemIo}
// summary.psci: Psci { compliant: bool, use_hvc: bool }
let madt: &[u8] = acpi.madt();
let mcfg: &[u8] = acpi.mcfg();
let fadt: &[u8] = acpi.fadt();
let spcr: Option<&[u8]> = acpi.spcr();
```

`init` returns `Result<Acpi, Error>`, requires APIC (MADT), MCFG and FACP
(FADT), and accepts missing SPCR. Invalid present SPCR is an error, not a fallback.
Serial addresses are physical/device addresses: the board must validate the GAS
and explicitly map MMIO with device attributes before touching registers. Never
add the HHDM offset to a UART address merely because ACPI reports it.

## Unsafe mapping/lifetime contract

Call once during single-threaded bootstrap, before other uACPI users. Caller must
validate that RSDP and all reachable ACPI table physical ranges refer to readable
ACPI RAM, are mapped at physical + HHDM offset and reserved for the kernel
lifetime, and do not overlap device MMIO. RSDP/root/SDT bytes remain immutable.
The explicitly acquired FACS shared pages below are the only exception to
firmware immutability; they expose no Rust byte references. Arithmetic checks are
not memory-map validation. `init` cannot infer a Limine memory map from two
integers. Limine base revision 6 maps ACPI reclaimable/NVS memory; validate ranges
against those entries and retain them, including all table pages. RSDP supplied
as a virtual pointer must be converted using checked subtraction by the caller.
The wrapper never maps/touches SPCR registers, MCFG ECAM, MADT controller bases,
or FADT control registers. Only uACPI table discovery invokes the HHDM mapper.
Prefer `unsafe init_with_regions(rsdp_phys, hhdm_offset, regions)` with
`regions: &[AcpiMemoryRegion]` (`{ start: u64, length: u64 }`). Every
uACPI map request, including nested DSDT references, must fit within one supplied
RAM range. Construct these ranges only from validated, retained ACPI RAM entries.
Range checking does not create HHDM mappings or verify page-table attributes.
A table crossing two adjacent entries is conservatively rejected. The two-argument
`init` places physical-pointer and mapping validity entirely on the caller.

`Acpi` retains read-only slices for required tables and optional SPCR. There is no
reset/reinitialization API: the permanent owner and table RAM stay alive.
Pure `parse_spcr(&[u8])` and `parse_psci(&[u8])` functions support host testing.

A failed initialization consumes the one-shot initializer too. Rust-owned, 16-byte-aligned metadata
is 16 KiB plus upstream inline descriptors; exhaustion returns `Error::Uacpi(2)`.
Strict checksum/signature checks are enabled. Malformed present tables return
errors; unknown SPCR UART kinds remain `SerialKind::Other(n)` for board rejection.
The board must validate width/access size and device-specific semantics before I/O.

Before using a SystemMemory SPCR port, the board calls
`port.validate_mmio_page(protected_ranges)` with every known retained
RAM/image/bootloader/ACPI/framebuffer range from the boot memory map. It rejects
any overlap with the entire 4KiB device page and yields `SerialMmioPage` for the
architecture mapper. This descriptor validation does not create a runtime
ownership registry: exclusive use remains the single-CPU board bootstrap's
unsafe obligation. Ordinary Reserved entries can describe device space and are
not treated as usable RAM; all other Limine memory types are protected.

## Permanent ownership and takeover integration

`Acpi` is the non-Clone successful ownership handle. It carries a private permanent
one-shot owner; table borrows exposed by its methods are tied to `&self`. Internal
static table references are justified only by this explicit permanent retention
contract. Dropping the handle does not release anything, reset acquisition, or
allow initialization again. Initialization failure also permanently consumes the
attempt, even before C runs. The acquisition gate uses AcqRel; a separate Release/
Acquire publication makes the initialized immutable callback context available.

The borrowed allowlist is copied into 256 bounded slots (`MAX_REGIONS`). The
caller's slice need not be static and may be destroyed immediately on return.
Overflow returns `Error::RegionCapacity`; empty, zero-length or overflowing
regions return `Error::Mapping`. There is no truncation or unchecked fallback.
`Acpi::retained_regions() -> Option<&[AcpiMemoryRegion]>` exposes the copied
physical reservations; `hhdm_offset() -> u64` exposes the unchanged mapping offset.
`None` is exclusively the temporary legacy two-argument `init` path, whose
reservation obligations must be tracked externally. New integration must use the
checked initializer; the legacy wrapper is also backed by the permanent owner.

The future boot-memory owner must retain `Acpi`, reserve **all** returned physical
regions (including nested DSDT/FACS backing), and preserve their mappings at
exactly the original HHDM addresses throughout takeover. RSDP/root/SDTs and all
unclaimed firmware pages stay RO. Only authenticated FACS shared pages may be
classified RW/NX Normal before takeover, under the unique capability below. It must also retain
kernel-image storage containing Rust metadata/context and the pinned C globals.
This library does not classify or round physical ranges to page boundaries; the
parent must validate whole-page coverage without mapping holes. On failed init,
boot must stop or retain the same reservations: C may already hold table pointers.
No relocation, reclamation or caller-requested reset is supported. Full AML
transition is now supported only through `Acpi::start_interpreter` below.

The C bridge no longer owns a metadata array or RSDP variable. It receives a
pointer to Rust's permanent aligned 16 KiB storage; both RSDP and map callbacks
read Rust's immutable owned context. The pinned dependency still has
`g_uacpi_rt_ctx`, its internal table array/inline descriptors, early-access flags,
and other runtime globals. They are private, permanent, single-bootstrap state,
not independent reentrant instances. The ownership gate covers every bridge
entry from Rust; the bridge and dependency symbols are not a public caller API.
No vendor changes are needed or claimed. This does not resolve BOOT-STATIC:
parent page-table and UART ownership and takeover evidence remain pending.

## Unsafe boundary evidence

The new owner uses three small unsafe operations: writing its unique permanent
context slot, forming the owner's shared reference, and reading the published
pointer in callbacks. The latter two see fully initialized storage that is never
mutated or freed. Metadata is addressed with `&raw mut`, never a Rust reference;
only the pinned C implementation mutates that allocation after acquisition.
The existing FFI initialization call now lends that permanent pointer and length.
Firmware slice construction and C table lookup remain the existing trusted
boundary, relying on the validated immutable mapping contract above. There is
no unsafe Sync implementation, public mutable storage, reset or reclamation path.
The policy unsafe-site ceiling is not changed by this crate-only task; parent
integration must account for the added sites through normal review.


## Frozen full-interpreter Host contract (ADR0021)

`host::Host` in `src/host.rs` is the exact native API. `unsafe host::install`
accepts `&'static dyn Host`, once, without initializing uACPI. The installation
cannot be replaced or removed. Caller serializes installation with bootstrap and
transition and supplies a real, accepted backend. A sole CPU still permits IRQ
reentrancy: every mutable backend structure must use explicit proper interior
synchronization. Host is `Sync`, methods never unwind through C, and required
infallible methods must work before installation. No default stub methods exist.

`unsafe Acpi::start_interpreter(&mut self)` requires both timer/IRQ prerequisites,
checked retained regions and an installed Host. It returns an exclusive borrowed
`pci::Interpreter`, while retaining all existing Acpi getters. Missing Host
returns Uacpi(14) before any transition. Legacy unchecked initialization cannot
transition. Once C is entered, failure permanently consumes transition too.
Parent must stop consumers on failure; uACPI may have registered permanent
resources before failing. Neither dropping Acpi nor Interpreter tears anything
down. There is no retry, reset, replacement or reinitialization API.

The supported upstream early-to-full initialization copies dynamic descriptors
out of early metadata, retaining their table references. The original buffer,
RAM and virtual mappings remain reserved forever. Upstream may perform internal
failure cleanup; retained RAM unmaps are still no-ops so borrowed immutable table
slices remain valid. Dynamic mapping is enabled only at transition, never merely
by Host installation. Requests overlapping a retained region without fitting it
entirely fail, rather than falling through to the dynamic mapper.

Native method obligations:

- `allocate(bytes)` transfers exclusive, non-null, non-sentinel, 16-byte-aligned
  storage of at least that size; `free(pointer, bytes)` consumes exactly that
  allocation with the pinned sized-free length. Pointer identities may not be
  reused before release. Allocation failure is an error; free(null) is handled
  in firmware without calling Host. Calls occur in normal/deferred context.
- `map(physical, bytes)` authorizes the **whole** span against real resources,
  retained RAM, cache attributes and aliases. It creates/tracks an owned lease,
  preserving byte offset, and returns neither null nor the all-ones sentinel.
  `unmap(pointer, bytes)` consumes one exact lease after final use. Duplicate
  maps need balanced leases/refcounts. No Host mapping may reuse/overlap the
  virtual addresses of retained early RAM. Host obtains the reservations and
  HHDM offset through the existing Acpi getters before installation. There is
  no blanket Reserved-memory or physical-address authorization.
- `memory_read/write(pointer, MemoryWidth)` apply native device ordering and
  exact-width accesses. These can receive early retained RAM pointers as well
  as Host mappings. The Host must authenticate the entire access and distinguish
  mutable FACS shared state from immutable table bytes; immutable tables cannot
  become AML write targets. Any access failure is fail-stop because upstream's
  memory callback ABI has no status result. No generic volatile shortcut hides
  missing architectural barriers. The transition requires valid writable FACS
  shared state if firmware uses it; the early table slices remain immutable.
- `pci_open(PciAddress)` authenticates a configuration-space resource even before
  namespace completion. Use `pci::Mcfg` independently of `PciRoot`; neither
  decoder grants mapping authority. Nonexistent device alone may return
  NotFound (uACPI deliberately translates that to absent-device semantics).
  Missing backend returns Unavailable/Unsupported, never NotFound or fabricated
  all-ones reads. `pci_close` consumes the device identity. Read/write widths are
  exact and bounded to an aligned 4 KiB function extent by firmware, with Host
  retaining any narrower hardware bounds. Outputs change only on successful reads.
- `io_map(base, bytes)` owns a SystemIO span; `io_unmap` consumes its identity.
  Host checks offset+width against that span on **every** read/write and executes
  one exact-width operation. Unsupported SystemIO reports Unsupported.
- `now_ns` uses a real monotonic counter in nanoseconds. `stall_us` waits at least
  the requested interval without relying on interrupt delivery. `sleep_ms`
  provides real millisecond delay in sleepable context. `thread_id` must identify
  the actual execution context and never equal all-ones; do not give IRQ/deferred
  contexts a false mutex-owner identity. No units or absolute clocks are guessed.
- Semaphores start with the requested units. `semaphore_wait` consumes one unit
  on success; Poll is one nonblocking attempt, Milliseconds waits at least the
  specified timeout unless successful, Forever waits without a fabricated timeout.
  `semaphore_signal` is IRQ-safe/nonblocking, gives one unit and wakes a waiter.
  `semaphore_free` consumes an object with no remaining waiters/users.
- Spinlock lock is infallible, disables local IRQs and acquires the real lock;
  unlock releases it and restores the exact prior InterruptState. The separate
  disable/restore methods apply to all local interrupts. Creation reserves the
  real object; free consumes it only when unlocked and unused.
- `interrupt_install(gsi, InterruptHandler)` registers the actual GSI route and
  returns a unique live identity. The parent applies the discovered SCI trigger/
  polarity and controller rules. Failure leaves no registered handler. Invoke
  only while live; `interrupt_uninstall(&Interrupt)` consumes registration on
  success after masking/unregistering and joining all in-flight callbacks. On
  failure the identity remains live. Firmware has no fake IRQ success path.
- `work_create` reserves an item and all scheduling capacity in normal context.
  `work_schedule` is infallible, allocation-free and IRQ-safe, with GPE work on
  the boot CPU. It schedules exactly one `Work::run`; do not invoke AML while
  holding an IRQ spinlock. Dequeue/update all item state **before** invocation:
  work may reschedule or free itself; never touch the item after calling it.
  `work_free` consumes an idle/dequeued item. `work_completion` first joins IRQ
  callbacks, then all transitively scheduled work. It must not return while
  another CPU/context is still executing callbacks. Upstream does not call it
  from IRQ/deferred work, preventing self-wait.

The C handles and function pointers are private implementation details. Kernel
code implements typed native identities and the encapsulated handler/work API.
Fallible methods return `HostError`; callbacks preserve exact error distinctions.
Unavailable services never count as success. Infallible no-host calls panic/
fail-stop; optional firmware Breakpoint/Fatal handling returns Unsupported.

See ADR0021 and `pci.rs` for the frozen extraction API. Bounded root output is
published only after complete validation. `_CCA`, local `_DMA`, IORT/DMAR/VIOT
are proof inputs, never a direct/coherent DMA capability. Parent must resolve
ancestor DMA constraints and IORT routing before approving a DMA domain.


## Authenticated mutable FACS pages (ADR0023)

Before takeover, `unsafe acpi.claim_shared_firmware(&validated_nvs)` returns
`Result<Option<SharedFirmware>, Error>`. Its caller supplies authentic retained
ACPI NVS RAM entries, never reclaimable/Reserved entries relabeled as NVS. It is
one-shot including failure, and unavailable after interpreter transition starts.
Hardware-reduced firmware or an absent FACS returns None. Selection matches the
pinned upstream preference for nonzero legacy firmware_ctrl over x_firmware_ctrl.

The wrapper copies only the fixed header scalars: it validates FACS signature,
64-byte alignment, minimum 64-byte length, arithmetic, complete retained NVS page
coverage, original mapping and page disjointness from every installed immutable
table plus RSDP and both present root tables. No FACS checksum is assumed. Pages
sharing any immutable table bytes are rejected, even if exact byte spans differ.
The temporary NVS list need not outlive acquisition. The actual RAM and mappings
must remain retained forever. Caller must relinquish all Rust byte references
and competing ownership of the complete claimed pages, including unused padding.

`SharedFirmware` is non-Clone and has no public constructor. `pages()` returns
`SharedFirmwarePages`, also available from `Acpi::shared_firmware_pages()`, with
read-only numeric getters `physical_start()`, `byte_length()`, `facs_physical()`,
`facs_byte_length()`, `hhdm_offset()`. No immutable/mutable FACS slices escape.
The numeric descriptor describes validated backing; it does not certify hardware
page permissions. Dropping the token never enables reacquisition or reclamation.

Parent splits only this page range into RW/NX Normal firmware-shared backing
before takeover. Other firmware stays RO. Keep the original HHDM address; do not
create a writable alias over an existing RO physical mapping. The Host consumes
the token only after verifying the actual mapping owner covers the requested
RW/NX Normal HHDM pages, and retains it permanently. Shared FACS reads/writes and
pinned C atomic operations then use that mapping without Rust byte aliases.
Failure to authenticate it must stop the selected FACS path before full init.

This is the precise exception to earlier blanket immutable-firmware wording:
immutable table slices remain valid and read-only; only the proven disjoint,
explicitly acquired FACS pages become hardware-shared writable RAM. FACS atomic
compare-exchange in pinned mutex.c bypasses the native memory-write callback,
so a callback rejection alone cannot make an RO FACS safe. See ADR0023 for Host
lifetime/verification and parent ADR0025 for the boot-manifest split.

Root extraction failures preserve the upstream status in `Error::PciRoot` with
`pci::RootStage` and the four-byte namespace node name (zero for traversal).
`diagnostic_log(&mut [u8]) -> usize` copies the retained first 4096 bytes of uACPI
warnings/errors without clearing them; a full destination can be truncated.
This includes early access and namespace loading: pinned namespace_load reports
individual AML table-load failures through logging but may itself return OK.
The bounded log is allocation-free and synchronized; no firmware/foreign call
runs under its lock, and ISR assembly never invokes firmware callbacks.
