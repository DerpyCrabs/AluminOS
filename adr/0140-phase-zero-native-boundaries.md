# Phase 0 native boundary inventory

The per-file ceilings cover the Intel ANV device owner and the other native
integrations added since ADR 0137. Pure register encoding, command construction,
frame signals, service orchestration and tests without unsafe operations retain
a ceiling of zero. Counting includes exported attributes, callback types and
the host test fixtures.

The Intel provider serializes C ABI operations on the device home. Client
contexts, provider pointers and dispatch closures must remain live through
synchronous completion. Clients must join CPU users before release. An unbound
record may reclaim backing only after retired GPU translations are invalidated.
The allocation helper now accepts a mutable MaybeUninit output slot. Only the
FFI callbacks convert the caller's pointer and reject null before allocation.
The same constraints apply to allocation into an inactive client's record set.

MMIO, MSR and cache maintenance require the platform's admitted hardware,
mapped ranges and ordering protocol. ACPI and PCI callbacks borrow host mappings.
DMA owners transfer buffers to devices and must observe quiescence before
reclamation. Native audio, camera, storage and wireless integrations borrow
descriptors or buffers across IRQ and hardware completion boundaries.

Scheduler, personality and native thread callbacks depend on owner affinity,
valid ABI arguments and matching join or release. Shell, windows and GPU
presentation retain their native objects until completion. Boot journal, console
and remote input have separate ceilings for their early platform and ABI access.

The inventory records existing operations. Each further increase needs review of
the specific pointer, lifetime, hardware ordering or ABI contract involved.

Frame-chain diagnostics read a pair of machine words after checking the live
thread's stack bounds and frame alignment. The platform selects the ABI frame
register and loads the words. Firmware reset uses a conduit obtained from the
FADT. The q35 watchdog accepts the TCO base only after identifying the admitted
SMBus function and checking its enabled I/O window.

Scanout publication requires a retired, exclusively owned destination and a
disjoint source of the same size. On x86 the platform streams full cache lines
and executes its publication fence. On ARM the platform copies into cached RAM
and cleans the owned range to the point of coherency. The VT-d context-entry
update orders publication before invalidation. Boot-record persistence cleans
lines covering a live static object, including its last byte.

NAK and NIL share the same synchronous C-unwind trampoline in
`toolchains/mesa/compile_guard.rs`. Its context remains live until the native
guard returns, and the callback takes its closure exactly once. Only NAK
imports the diagnostic logging and loop estimation hooks.

The ext4 channel shares requests across scheduler homes while its device and
inline progress stay on one CPU. HomeProgress records that CPU when installed.
Each public callback checks the architecture-reported home before it accesses
the borrowed service. Its private trait reference cannot enter a Send task.
The service then checks scheduler identity and masks interrupts while borrowing
its worker. An independent review covered both Send and Sync implementations.

The x86 primary idle probe runs before AP publication. Its bootstrap mask owns
the sole outermost token with IF initially set. The one-shot permit identifies
the current TSC deadline generation. An IRQ arriving just before HLT remains
deliverable through the interrupt shadow of STI. CLI restores exclusion before
Rust resumes, and the original token restores IF after the wait. An independent
review covered the instruction sequence, restoration and terminal error paths.

The host mapping test publishes a removal plan produced by its own inspected
tables. It retains the exclusive arena token, uses the observed page count and
preserves zero hardware bits. No processor walks these host-test tables. The
additional publication call was independently reviewed.
