# ADR 0055: Retain a real x86-64 Ladybird entry before native bootstrap

Status: compiled entry and relocatable closure; strict executable link blocked
on actual personality backends. No native execution claim.

The next prerequisite after the full native LibWeb/LibWebView archives is a
small callable function built against those same pinned dependencies. The
implementation lives only in [personality/libc/native-entry](../personality/libc/native-entry/README.md).
It constructs and destroys a genuine AK String and parses a genuine LibURL URL.
It neither rewrites the browser nor substitutes a parser, allocator or libc.
The current native HTTPS work remains separate and is not used by this probe.

The Spark2-only serial build produced an x86-64 C ABI archive for
`aluminos_native_entry_v1`. The direct strict static link uses section GC, real
sysroot archives and explicit entry/bootstrap roots. It retains 164 members
from 12 libraries and fails with 108 unresolved personality imports. Exact
commands, source/library/object hashes, extraction reasons, maps and failures
are checked in under `native-entry/evidence/x86_64`. The large relocatable
closure stays at the exact Spark2 path documented in the README.

## What the finite bootstrap must establish

[The frozen runtime ABI](../personality/libc/RUNTIME-ABI.md),
[runtime-v1.h](../personality/libc/include/aluminos/runtime-v1.h) and
[startup-v1.h](../personality/libc/include/aluminos/startup-v1.h) remain normative.
The following are requirements on personality glue backed by real typed native
services, not new Linux/kernel entry points or a new untyped hook table.

1. **Early allocation and diagnostics.** Supply page-aligned, zeroed owned memory
   for `int AnonAllocate(size_t, void**)`, paired `AnonFree(void*, size_t)`, and
   the retained VM operations. These cannot recursively use uninitialized libc.
   Provide `void LibcLog(char const*)` and non-returning `LibcPanic()` before any
   assertion/allocator/constructor. Use real native ownership and error results.
2. **Initial thread and TLS.** Supply a real stable positive `pid_t FutexTid()`
   and exact current stack bounds. Allocate fresh TCB, keys, DTV and TLS storage
   with native memory. Consume the compiled `aluminos_libc_tcb_layout_v1`, not
   a guessed Rust struct: this pin's x86 TCB is 152 bytes, alignment 8, with
   1,024 16-byte keys and two DTV pointers. Call
   `aluminos_libc_construct_tcb_v1(storage, bytes, keys, keys_bytes, dtv,
   dtv_count, tls_image, canary)`, check its return, then populate real TID,
   stack bounds and guard fields using the descriptor. Copy final `.tdata`, zero
   `.tbss`, and set DTV[1] to actual TLS module data. x86 variant-II TLS precedes
   FS base; FS base points at the TCB, whose self pointer is at offset zero.
3. **Publish readiness before protected frames.** Obtain a nonzero secure canary
   through the parent's real entropy facility. Install the TCB/FS base on the
   current thread before calling `aluminos_libc_publish_initial_tls_v1` and check
   success. The publication helper has no protected prologue; the entry and
   upstream AK code do. Preserve FS across scheduling; interrupt paths must not
   accidentally enter libc with an incompatible TCB. Initial bootstrap itself
   must not depend on libc TLS or protected C++ before readiness.
4. **Synchronization and subsequent threads.** Implement
   `FutexWait(int*, int, timespec const*)` as compare-and-block without lost
   wakeups, `FutexWake(int*, bool)` with one/all semantics, and real scheduler
   identity. Retained glue also requires `AllocateTcb`, `PrepareStack`, `Clone`,
   `TcbSet` and `ThreadExit`, even though this source does not spawn a thread.
   A child enters `aluminos_libc_thread_enter_v1` on its independently scheduled
   stack and follows the real upstream TID publication protocol. Finish stack,
   keys, TLS and TCB reclamation; upstream's join TODO is not solved here.
5. **Startup and constructors.** Before walking init arrays, adapter state must
   be ready. `void Startup(int*, char***, char***)` supplies real image-lifetime
   argv/environment vectors, not an ELF/Linux entry stack. Startup can allocate
   while initializing the environment. Retain its archive member explicitly,
   run preinit followed by priority-sorted init once, and only then call the
   ordinary C entry from the Rust parent. Provide a linker image identity for
   `__dso_handle`. Component shutdown must handle atexit/fini exactly once while
   callbacks and allocator services remain valid; `Fini` is not machine exit.
6. **Other retained imports.** The checked-in 108-symbol list is the complete
   current link obligation, including filesystem, stdio, identity, clocks,
   socket and VM adapters. Their types/flags/errno translation remain inside
   the personality. Parent memory/FS/thread work must be connected through those
   signatures; native HTTPS bindings alone do not define them. No typed adapter
   providing this closure was found in the inspected personality/kernel/service
   sources, so no successful link was attempted with fabricated providers.

The service surface required by the current binary is larger than the semantic
path of one URL parse: coarse `.text` sections in the prebuilt libc glue/sysdeps
retain their other wrappers. This is a measured packaging constraint, not a
request to implement POSIX in the kernel. A later targeted build with per-function
sections can establish a smaller honest closure. Until then, implementing only
the early-bootstrap items above cannot make this exact strict link pass.

## Measured lifecycle/TLS facts

The direct-link map retains eight init pointers (64 bytes): libc
`options_elf_generic_startup.cpp.o` at priority 50, file I/O at 51, then
TextCodec Decoder, TextCodec Encoder, AK Format, libc global config, locale,
and time. One fini pointer (8 bytes) comes from `options_lsb_generic_dso_exit.cpp.o`
and resolves to `__mlibc_do_destructors`. The preinit range is empty. The explicit
startup root is `_ZN5mlibc9init_libcEv`; absence of that root silently omitted
startup in the first investigation.

The current closure has no initialized `.tdata` and has `.tbss` size `0x3c0`
(960), alignment 16. Its retained TLS storage comes from allocator (0x230),
locale (8), stdlib (0x10), errno (4), stdio (0x100) and time (0x70), with padding.
The evidence records relocations and member ownership. There is **no successful
final ELF/PT_TLS**: these are subset section measurements. The final parent ELF
may retain more TLS and must compute its own variant-II offsets, p_filesz,
p_memsz and p_align; do not hard-code 960 into the scheduler. The current
archives use local-exec TLS; dynamic TLS/loading is not provided.

## Continuation into real LibJS and LibWeb

The source path is already present on Spark2 under
`/home/crab/Projects/AluminOS-cxx-entry/native-source/ladybird/`:
`Libraries/LibJS/Runtime/VM.h` exposes `JS::VM::create()`;
`Libraries/LibJS/Script.h` exposes
`JS::Script::parse(StringView source_text, Realm&, StringView filename = {},
HostDefined* = nullptr, size_t line_number_offset = 1)`.
This requires a real initialized VM/Realm, GC roots and owner-thread lifecycle.
It is the next genuine JS parse/evaluation path, not a claim that this AK/URL
archive contains or executes JS. For the full browser use the existing
`personality/libc/browser/Engine.cpp` path: install the real font provider,
initialize the upstream main-thread VM, then ResourceLoader/Page and navigation.

The parent native browser design requires low-VA GC allocations. Preserve that
requirement when provisioning native memory; this AK/URL probe has no LibGC and
cannot validate it. Do not confuse high-address executable placement for
`-mcmodel=kernel` with where GC-managed allocations may live. The pinned
`LibJS/Runtime/Value.h` stores 48 pointer bits, and
`LibGC/NanBoxedValue.h::extract_pointer_bits` sign-extends bit 47 on x86-64.
This source establishes a canonical-48-bit representability constraint, not a
proof that every high-half browser allocation is safe; it does not remove the
parent's low-VA requirement. Final acceptance must exercise real GC roots,
stack scanning and allocation in that low-VA range. No ARM target was compiled
and no VM/guest was run for this prerequisite.

## Addendum: isolated section rebuild narrows the x86 entry (2026-10-26)

The follow-up [section rebuild handoff](../personality/libc/native-entry/SECTIONS.md)
supersedes the **108-import binary packaging obligation for this exact entry**.
Serial Spark2 builds of 18 demonstrated coarse TUs (14 libc/personality, three
AK, one ICU) retain the original source semantics and compiler flags, adding
function/data sections. Original archives, entry and earlier evidence remain
intact. Four isolated measurements gave 108 → 76 → 26 → 26 → 24 imports.
The final direct strict static link still exits 1, with exactly 24 personality
imports and no other undefined symbols. No executable or native execution is
claimed. No local build/test, ARM target or guest ran for this follow-up.

The retained suffixes of `aluminos_libc_v1_` are:
`AnonAllocate`, `AnonFree`, `ClockGet`, `Close`, `Dup2`, `FdToPath`, `Fini`,
`FutexTid`, `FutexWait`, `FutexWake`, `GetEntropy`, `GetPid`, `Isatty`, `LibcLog`,
`LibcPanic`, `Open`, `Read`, `Seek`, `Startup`, `Stat`, `ThreadExit`,
`ThreadGetname`, `Write`, `Yield`.

Thus VM map/protect/unmap, TcbSet, AllocateTcb, PrepareStack, Clone and stack-info
providers are no longer imports of this probe. The parent must still allocate
and initialize initial TCB/keys/DTV/TLS, install/preserve FS, supply secure canary
and real thread identity, then publish readiness before protected frames and
constructors. AnonAllocate/Free must have genuine owned-memory semantics;
existing heap capacity does not establish that ABI. ThreadExit remains through
C++ once/guard condition-variable cancellation. The fd_file vtable genuinely
retains reopening/duplication and file I/O. Low-VA/guarded mapping and subsequent
LibGC/LibJS requirements are not validated or removed by this link narrowing.

Eight init pointers and one fini pointer remain. No initialized TLS is retained;
the measured `.tbss` is now 0x23c (572) bytes at alignment 8, comprising allocator,
locale and errno. This supersedes the earlier subset measurement of 960 bytes,
not the requirement to compute TLS from the final parent ELF.

The original entry must link directly with the isolated run-04 libc/AK/ICU
archives and remaining original libraries; do not use the old merged relocatable
closure or overwrite the sysroot. The handoff records absolute remote paths,
SHA256s, all exact compile/link commands, maps, retained relocations and source/
object hashes. Preservation checks confirm unchanged original archives, identical
archive member lists/order and untouched-member bytes, and identical exported
definitions for every rebuilt TU. No stubs, deleted symbols, semantic substitutes
or unresolved suppression were used. The 24 imports are the smallest measured
set in this investigation, not a proof of a globally minimal call graph.

### Parent linker integration

The x86 production linker now retains preinit, priority-sorted init and fini
arrays inside its read-only image range, defines the image's `__dso_handle`,
and emits a PT_TLS template with explicit start/file-end/memory-end/alignment
symbols. Ordinary BSS starts after TLS NOBITS so retained image ranges do not
alias. Alignment above 4096 is rejected. No archive root or constructor is
implicitly executed by this layout change.

`tests/cxx-layout/check.py` failed first against the prior linker, then passed
on Spark2 for initialized TLS, the actual entry's TBSS-only shape and no TLS.
It inspects actual linked bytes, symbols and program headers. This is not a
replacement for final genuine C++ ELF inspection or the upcoming guest run.

### Genuine fused link experiment and discovered startup requirements

Spark2 `cxx-link.UMyuAJij` linked the actual kernel and pinned 12-archive
AK/LibURL closure successfully. All strong imports resolve. Three intentionally
weak optional hooks remain (`ak_assertion_handler`, `frg_log`, `frg_panic`). This
was not activation: the first fixture never installed its Activation slot, so
LTO folded exports into early-fatal paths. A corrected link fixture roots the
real slot-install method to retain publication and runtime implementations.

Inspection also found libc's genuine `strcmp` IFUNC (one IRELATIVE relocation)
and executable `__lcxx_override`/`.iplt` orphans after `__text_end`. The parent
linker now includes those executable sections inside text and places retained
relocations in read-only coverage with `__rela_start/end`. The ELF fixture was
extended with actual IFUNC and override sections: it failed on escaped text,
then passed. Actual IFUNC resolution is still required before C++ execution;
link success alone does not initialize its GOT slot. No resolver is fabricated
and no dynamic relocation is silently ignored.

The second fused link (`cxx-link.cVDnSdpl`) exposed incorrect page padding
inside SHT_RELA; llvm-readelf reported a section size not divisible by 24 and
llvm-objdump aborted. That ELF is retained as a failed layout experiment.
Padding now has its own read-only output section. A regression inspects actual
ELF section sizes (red 4056 versus required 24, then green).

Final focused link `spark-2:/home/crab/Projects/AluminOS-runs/cxx-link.3KFqdNDx`
passes with real Activation publication retained: disassembly of AnonAllocate
contains runtime admission and allocation logic, not just early fatal. All
strong imports resolve; the same three weak optional hooks remain. Final ELF
has page-aligned RX/R/RW loads, eight init callbacks, one fini callback, PT_TLS
filesz0/memsz572/alignment8, and exactly one valid IRELATIVE relocation. Saved
commands, archive pins, source hashes, ELF hash, headers, map, symbols and
publication disassembly are under `tests/cxx-layout/evidence/native-final/`.
No callbacks or C++ entry were executed; resolver, TLS publication and real
runtime construction still precede any guest acceptance.
