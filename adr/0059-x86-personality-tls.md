# 0059 — Owned initial x86 personality TLS

Status: implemented, host arithmetic tested and x86 production boundary checked;
not linked into the parent, activated, or executed on target.

The initial native C++ entry needs the upstream mlibc TCB, not ProbeTls's single
word. `arch/x86_64/personality_tls.rs` implements one fused static TLS module
with variant-II placement. No parent module, linker, kernel, runtime, or scheduler
integration is part of this change. No ARM target implementation is supplied.

## Frozen parent interface and authority

`TcbLayoutV1` is repr(C), exactly the eighteen u64 fields in
[`startup-v1.h`](../personality/libc/include/aluminos/startup-v1.h).
`TlsMetadata` carries the final ELF's p_filesz, p_memsz, p_align, p_vaddr and
p_offset. `Layout::calculate` checks the compiled descriptor pin, size ordering,
nonzero power-of-two alignment, aligned starts, address/file overflow, all owned
layout arithmetic, and isize bounds. Nonzero PT_TLS first-byte offsets are
explicitly unsupported and rejected. There is no numeric-to-memory authority.
The caller must authenticate the actual final ELF, its sole static TLS module,
resolved local-exec relocations, exact initialized bytes, and matching helper.
This module is not an ELF parser or dynamic TLS loader.

`InitialThread::new(tid, bottom, top, guard, canary)` validates positive i32 task
identity, nonempty non-null usable stack range, possible below-stack guard range,
and nonzero canary. These checks cannot certify a real scheduler identity, stack
capability, guard mapping or secure entropy. Those are explicit obligations of
`unsafe Owner::construct(frames, metadata, initialized, descriptor, thread)`.
`initialized` must be exactly p_filesz bytes from the final image. In particular,
572-byte .tbss/align-8 is an intermediate probe measurement, never an owner
constant. Size and placement are derived anew for every supplied final image.

Construction requires authentic `Frames`, the sole foreground CPU and real
interrupt masking across allocation, memory initialization, C construction,
field population, and any error rollback. The parent uses its BootstrapHost or
its already-established bootstrap masking contract. No fake Host is introduced.
The C helper must be the genuine early-safe, nonallocating, nonunwinding symbol.

Storage is one contiguous `Pages` lease. Allocation allows extra virtual-address
alignment padding because HHDM does not necessarily preserve physical alignment
above 4 KiB. The TLS-to-TP distance is round_up(p_memsz, p_align); extra TCB
alignment is placed *before* TLS, so p_align < alignof(TCB) still matches TPOFF.
The allocation also contains disjoint aligned TCB, LocalKeys and two-pointer DTV
regions. All bytes are initialized, .tdata copied and .tbss/padding zeroed.
Rust slice borrows end before C++ placement construction. The genuine
`aluminos_libc_construct_tcb_v1` constructs upstream objects and internal list
invariants, selfPointer, canary, cancellation state, keys and DTV. Only then do
bounded descriptor-directed writes populate tid (i32), stackSize, stackAddr and
guardSize (LP64). There is no guessed zeroed TCB substitute or injectable helper.

`Owner::thread_pointer()` returns the raw FS base/TCB address only for trusted
startup and scheduling. `Owner::canary()` supplies the publication seed. No
mutable reference or byte view escapes. There is no scheduler dependency or
`Tls` implementation yet. C++ is allowed to mutate the storage after publication;
Rust does not subsequently view it through references.

Drop deliberately retains the Pages lease via ManuallyDrop. `unsafe reclaim`
is the sole release path and requires completed C++ teardown, no live C pointers,
protected frames, saved contexts or CPU using this TP, and real allocator/IRQ
exclusion. Dropping/forgetting the Rust handle does not waive the constructor's
requirement to retain Frames, its mapping owner, and the stack for the whole
component lifetime. This conservative policy can leak storage; it cannot silently
return live TLS pages to the allocator.

## Parent activation sequence (not performed here)

Use the existing narrow privileged APIs in
[`context.rs`](../arch/x86_64/context.rs): read and retain the **actual prior FS**
with `thread_pointer`, install the owner's pointer with `install_thread_pointer`,
and read it back. A constant zero is not a prior-FS value. This must occur on the
same CPU with IRQs masked and no live protected/arbitrary C++ frame relying on
the previous FS. This module adds no redundant MSR primitives or automatic
scope guard that could restore FS during C++ unwinding.

Only after successful installation may the parent call genuine
`aluminos_libc_publish_initial_tls_v1(owner.thread_pointer(), owner.canary())`
once, then constructors in final-image priority order. The parent must handle
publication failure before entering C++, retaining or safely quiescing the owner.
A temporary install may restore the recorded prior FS only after every component
frame/reference requiring current TLS has stopped; permanent component lifetime
and scheduler context preservation are the normal integration path. Publication
changes upstream global state and is not undone by restoring FS. No ready,
startup-success or activation token is minted by these numeric checks.

## ABI source and evidence

Normative sources: [`RUNTIME-ABI.md`](../personality/libc/RUNTIME-ABI.md),
[`startup-v1.h`](../personality/libc/include/aluminos/startup-v1.h), genuine
[`glue.cpp`](../personality/libc/sysdeps/aluminos/glue.cpp), and
[`SECTIONS.md`](../personality/libc/native-entry/SECTIONS.md).

The existing compiled x86 descriptor is independently extracted from the actual
Spark2 sections-04 `sysdeps_aluminos_glue.cpp.o`, not inferred from a host C ABI:
[`compiled-descriptor.json`](../tests/personality-tls/evidence/compiled-descriptor.json)
records its SHA-256 and eighteen values. This matches existing
[`tcb-layout.json`](../toolchains/cxx/evidence/runtime/x86_64/tcb-layout.json):
TCB size 152/alignment 8/TP adjustment 0, key size 16/count 1024. All descriptor
members are pinned, rejecting overlapping/changed offsets before any write.
The companion symbol evidence confirms a defined construction helper. Extraction
reads ELF64 sections only; it neither rebuilds nor executes that object.

Spark2-only verification, at most eight jobs, in isolated
`~/Projects/AluminOS-runs/personality-tls-0059/source`:

- Initial preimplementation test run failed because the module did not exist
  (`red.log`); this is API red evidence, not a behavioral failure.
- Five host tests pass (`green.log`), covering descriptor shape, overlapping and
  invalid offsets, TPOFF/TCB padding, region separation, arithmetic overflow,
  malformed segment metadata, identity, stack and entropy numbers.
- Four behavioral negative controls each fail the relevant assertions: accepting
  a bad descriptor, losing TCB padding, wrapping arithmetic, and losing the
  low-alignment TLS offset. The first sensitivity run revealed missing alignment
  and overflow assertions; these were added before the recorded passing run.
- `cargo check -p aluminos-kernel --target x86_64-unknown-none -j8` passes with a
  temporary module hook and typed constructor boundary in the **isolated copy**.
  It checks the real production Frames/Pages and Owner code; it constructs no
  synthetic memory authority and executes nothing. Fixture text and full log
  are retained. No parent source hook is added to the working tree.

Reproduction: [`verify-spark.py`](../tests/personality-tls/verify-spark.py) and
[`inspect-abi.py`](../tests/personality-tls/inspect-abi.py). No local builds/tests,
VMs, target execution, ARM target builds or subagents were used. Host tests run
on Spark's host architecture and exercise only the arithmetic module.

Exact new first-party Rust unsafe keyword count: **5** in production: one C
extern block, two unsafe function declarations (construct/reclaim), and two
unsafe blocks (construction/field writes and lease release). Host test code has
**0**. The remote-only compile fixture has **1** unsafe function-pointer type and
no unsafe operation/block; it does not call the constructor. Existing Frames and
context unsafety is unchanged and outside this delta.

Actual helper linkage and final ELF TLS/TPOFF validation remain parent work.
The existing real entry closure still reports 24 imports in SECTIONS.md; this
owner does not implement them, link a final executable, or establish working
allocator/futex/constructor behavior. No stub helper, fake provider or ignored
undefined symbol is supplied. Reclamation and actual FS/C++ lifecycle still need
integration verification before claiming executable native entry success.

### Parent integration: assigned thread identity before TLS construction

The scheduler now exposes `prepare_thread()` and consuming
`spawn_prepared(prepared, stack, tls, task)`. `PreparedThread` is non-cloneable,
contains a private scheduler identity, and exposes only its assigned `ThreadId`.
This resolves the initial TCB's need for a genuine thread ID before publication.
No scheduler Core borrow or mask spans caller TLS construction. The token does
not reserve a slot; capacity is checked at publication. Discarded identities are
never reused. Register the backend/TCB only after successful publication and
before dispatch. Existing `spawn` uses the same path. Caller setup/drop masking
obligations remain unchanged.

Focused Spark3 evidence is in `tests/personality-tls/evidence/prepared-thread/`:
the new API test first failed to compile, then all nine scheduler host tests
passed. The test verifies rejection by another scheduler and preservation of
the assigned identity through publication/join. Production adds no unsafe sites;
the host test adds one unsafe scheduler acquisition. This is not C++ guest
execution or TLS publication acceptance.

### Parent foreign-entry context hook

Before accessing personality state, the parent will short-circuit the x86
installed-controller CPU/IRQ check and `BootstrapHost::foreground_available()`.
The latter uses nonpanicking atomic admission, rejects poison and deferred
SCI/work callbacks, and releases admission immediately. It never calls `with`,
allocates, or holds a borrow across scheduling. Existing allocation masks remain
valid. This applies to the admitted single-CPU xAPIC environment; unknown or
uninstalled context is denied. Evidence and exact scope are in
`tests/foreign-context/README.md`. No guest activation is established yet.
