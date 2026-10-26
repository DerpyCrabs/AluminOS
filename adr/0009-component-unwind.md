# 0009: Owned component unwind and restart

Status: accepted for the scoped owned-graph boundary on both targets. All eighteen
guest images passed their expected outcomes. The independent
[acceptance audit](../audits/2026-10-26-component-unwind-acceptance.md) approves
BOOT-ABORT retirement without extending its expiry. General runtime and whole-M1
acceptance remain separate work.

## Decision

Use the native aarch64 and x86-64 backends of `unwinding = "=0.2.10"`, default
features disabled, with `unwinder`, `fde-static`, `personality`, `panic`, and
`dwarf-expr`. Both profiles use panic=unwind; both target configurations explicitly pass
`-Cpanic=unwind` and force unwind tables. Cargo on the pinned nightly omits
the panic flag for a profile value of unwind, leaving these freestanding
targets at their abort default. The initial linked images therefore had FDEs
but no catch landing pads and failed in both guests with `unwind-returned`.
Explicit target flags correct this; a kernel compile-time cfg guard rejects
an abort strategy. The actual kernel runner must rebuild core and alloc with
`-Zbuild-std=core,alloc -Zbuild-std-features=`. Merely changing the kernel
profile does not replace the precompiled aborting core.

Primary implementation sources are the upstream
[panic wrapper](https://github.com/nbdd0121/unwinding/blob/v0.2.10/src/panic.rs),
[catch intrinsic bridge](https://github.com/nbdd0121/unwinding/blob/v0.2.10/src/panicking.rs),
[static FDE finder](https://github.com/nbdd0121/unwinding/blob/v0.2.10/src/unwinder/find_fde/fixed.rs),
and [x86 backend](https://github.com/nbdd0121/unwinding/blob/v0.2.10/src/unwinder/arch/x86_64.rs).
Revision, archive checksum, licenses, and the single nightly compatibility
change are recorded in [vendor provenance](../kernel/vendor/README.md).

Both linkers retain EH frames and LSDA in the existing read-only/NX segment,
with `__eh_frame`, a zero-length terminator, and text-only
`__executable_start=__text_start` / `__etext=__text_end` bounds. Static lookup
does not need `.eh_frame_hdr`. The x86 arch-local initializer clears CR0.EM/TS,
sets CR4.OSFXSR, initializes x87, and loads valid MXCSR after owned takeover.
It does not enable SSE in global compiler target flags. aarch64 entry already
enables FP. Architecture selection stays in the existing host build script.

## Boundary and ownership

`component_runtime::smoke(&mut board::Console, Psci)` is a trusted boot-only
entry, after heap initialization. The private monomorphic catch invocation
creates and moves the entire allocated RAM filesystem graph through nested
Rust frames. It does not catch a borrowed mutable filesystem and resume it.
The custom panic handler owns a formatted panic payload and calls
`unwinding::panic::begin_panic`; catch drops the returned payload before heap
measurement. No unwind crosses kernel_main's C ABI or the firmware C boundary.

Three separate nested guards increment an external observation cell once each.
The two cycles assert three drops, reclaim the filesystem's map/string/vector
allocations and the exception/payload, exercise fresh CRUD with a new tree,
and read an independently owned sentinel filesystem. The allocator's existing
bitmap gives actual live rounded bytes, including padding; each cycle compares
that measured value before and after. This proves owned-graph cleanup on a
shared heap when observed in the guest, not accounting around leaked memory,
a per-component heap, fault isolation, or recovery from arbitrary unsafe code.

A private stack context lends the console exclusively to the fatal sink only
while catch is active. The component cannot access the console. The pointer
is cleared on normal scope exit and atomically taken before fatal formatting;
no public raw-hook registration API exists. Cleanup panic is detected before
another exception/payload allocation and emits `COMPONENT FATAL recursive-panic`
then `TEST FAIL`, drains the bounded polling console, and calls board failure
exit. `test-component-fatal` selects this destructor panic and excludes memory
probes and test-fail. Before heap/boundary, panic remains fatal; no console is
assumed to exist there. Foreign exceptions, corrupt DWARF, allocator corruption,
interrupt/SMP reentrancy and arbitrary payload destructors are outside this
small trusted boot contract.

## Unsafe accounting and validation

Exact source-policy ceilings (comment/string masking):

| File | Ceiling |
| --- | ---: |
| kernel/src/main.rs | 18 |
| kernel/src/component_runtime.rs | 2 |
| kernel/src/heap.rs | 6 |
| arch/x86_64/unwind.rs | 2 |
| arch/x86_64/mod.rs | 6 |
| kernel/build.rs | 0 |

The new runtime unsafe blocks dereference only the scoped fatal context and
its exclusive console pointer. The arch initializer requires sole-CPU
privileged state ownership. Generated platform code only selects the unsafe
initializer function pointer. Vendor internals are a separate explicitly
registered trust boundary; ordinary filesystem/component code remains
`#![forbid(unsafe_code)]`. Policy/ceiling edits and independent review belong
to the parent integration.

On isolated Spark 2, nightly-2026-10-26 (rustc 1.101.0-nightly 76456a688), the
normal and destructor-fatal release images compile and link for both
`x86_64-unknown-none` and `aarch64-unknown-none` using rebuilt core/alloc.
The existing ELF layout check passes for both normal images: all allocated
sections are covered by the expected contiguous page-aligned LOAD segments.
After the explicit panic-strategy correction, both normal ELFs contain
`rust_eh_personality` and real exception landing pads invoking `do_catch`
(x86 `0xffffffff80002adb`, ARM `0xffffffff80003eec` in the isolated build).
The pre-correction compile/layout success did not detect the missing catch
path; the first parent guest run exposed it on both architectures.
These checks do not establish runtime unwinding. No QEMU was run by this
implementation task; the parent's same-boot two-cycle/fatal guest matrix is
the required behavioral proof. Exact serial records are specified by the
parent's evidence parser, and no fatal image may emit `COMPONENT restart=ok`.
