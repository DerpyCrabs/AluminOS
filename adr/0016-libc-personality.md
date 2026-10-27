# 0016: Native libc headers and real Ladybird minimal archives

Status: **archive compile milestone achieved on both architectures**, 2026-10-26.
Runtime libc and browser acceptance remain blocked. This continues ADR 0013;
its first missing-header failure is now historical. Owned scope is
`toolchains/cxx/`, new `personality/libc/`, and this ADR. No existing arch, kernel
or policy file changed. No QEMU, subagents, commits, local builds or system
package installs were used. All compilation/verification ran on isolated Spark 2
with at most eight jobs, reusing its existing private tool prefix and downloads.

## Decision

Retain LLVM 19.1.1, Ladybird `197c851802f23cf956800d8dfe5083e18a424490`, and mlibc
`18b69d3716ae68e56c6868abbed8abde9040b14b`. Add a real mlibc `aluminos` headers-only
sysdeps selection, matching the header-install approach of Managarm/Keyronex.
Adopt mlibc's existing LP64 ABI bits (including errno values and stat layouts)
inside the C personality; do not confuse their Linux-compatible numbering with
a Linux runtime. POSIX/glibc-style/BSD library declarations are selected, Linux
API support is disabled, and full libc runtime builds explicitly fail until
native sysdeps exist. Install actual Meson-generated mlibc headers and config.

Build static libc++ and libc++abi from the same LLVM release with pthread API,
RTTI, and exceptions off; localization, filesystem and random_device are off for
this limited consumer set. Use target simdutf 7.4.0 and FastFloat 8.1.0, exactly
the candidate manifest versions. New source pins, SHA256 values, licensing and
trust details are in the [personality README](../personality/libc/README.md).
Do not claim these choices cover the full browser or validate the IME backport.

All target compilation uses `CMAKE_SYSTEM_NAME=AluminOS`,
`*-unknown-aluminos`, freestanding mode and an explicit native sysroot. No Linux
predefined macro or host headers are used. Header order is libc++ wrappers,
mlibc, then compiler builtins; freestanding Clang's own `limits.h` otherwise
suppresses the POSIX header and loses PATH_MAX. Runtime self-builds omit the
installed libc++ path to avoid duplicate wrapper/include_next recursion.
`_GNU_SOURCE` enables needed personality declarations, not Linux code paths.

CMake static-library try-compiles cannot demonstrate runtime library presence.
Explicit false cache results for absent runtime libraries avoid spurious
`pthread`/`rt` dependent-library directives. No fake Threads package, generator,
libc archive or success stub is installed. All unresolved functions remain
visible to a final whole-archive link.

## Minimal upstream changes

Versioned patches live under `personality/libc/patches/`:

- mlibc: AluminOS sysdeps selection and AArch64 TCB read using TPIDR_EL1 under
  `__aluminos__`. Preserve its existing TCB offset convention; x86 uses FS:0.
  This is preparation for native TLS startup, not proof the TCB accessor runs.
- Ladybird: `AK_OS_ALUMINOS`; errno-returning direct-call declarations for
  entropy, stack bounds and image resource path; pthread-handle debug identity.
  No engine algorithm is replaced. The native calls have **no definitions**.
- A restricted Lagom option returns after the original AK/LibCoreMinimal target
  definitions. Both original source lists are compiled in full. Neither target
  requires generated IPC, so the host LagomTools stage is unnecessary here;
  no fake import replaces it. Broader engine builds still need real host tools.
- simdutf: remove an unused `<iostream>` include, allowing its unchanged base64
  implementation to use the minimal libc++ configuration.

Optional stack trace dependencies are disabled. Ladybird retains its upstream
stack protector flags; the inventory therefore requires real stack guard/fatal
support. x86 still has no red zone, and AArch64 retains AAPCS64, strict alignment,
no outline atomics and EL1 TLS. Preserve FP/SIMD state in later native runtime
integration. No new architecture headers were needed: compile-only architecture
assertions reside in `toolchains/cxx/probe/abi-contract.c`, not the personality.

## Evidence

[Raw evidence](../toolchains/cxx/evidence/native/) and reproducible
[commands](../personality/libc/README.md) record:

| Artifact | AArch64 bytes | x86-64 bytes | Object count |
| --- | ---: | ---: | ---: |
| liblagom-ak.a | 1,207,940 | 1,153,820 | 38 |
| liblagom-coreminimal.a | 352,072 | 316,806 | 12 |
| libsimdutf.a | 471,684 | 969,770 | 1 |
| libc++.a | 699,480 | 688,328 | 42 |
| libc++abi.a | 740,374 | 695,030 | 17 |

Every audited member is an ELF64 relocatable of the correct machine type.
Both native sysroots contain no shared objects. The ABI probe checks LP64,
64-bit time/offsets, stat layouts, pthread handle size, PATH_MAX/errno, no Linux
macro and freestanding mode. Disassembly confirms TPIDR_EL1 on ARM and FS/TPOFF32
on x86. It does not initialize or execute TLS.

A complete link of all five archives with `--whole-archive -static
--no-undefined`, no GC and no undefined-symbol bypass returns **1** for each
target. Cross-archive symbol subtraction reports 187 required externals on ARM
and 176 on x86; LLD confirms 184 / 173 unresolved. The difference is three
linker-provided symbols (`__dso_handle`, libc++ override section boundaries).
Both have two weak references (`__cxa_thread_atexit_impl`,
`ak_assertion_handler`) with upstream fallbacks. Symbol inventories and raw LLD
errors are deliverables, not exceptions to the link requirement.

A separate fresh tree reconstructed from the cached archives and checked-in
patches matches the working mlibc and Ladybird trees byte-for-byte. No bootstrap
was run over patched sources. About 67 MiB of new downloads was needed; only
LLVM CMake modules were extracted from the 65 MiB LLVM archive. The retained
workspace measured 1.3 GiB, plus 271 MiB for that clean reconstruction. No full
LLVM compiler, vcpkg closure or browser dependency build was attempted.

## Next native implementation

Use the actual symbol inventory, distinguishing libc implementation from kernel
calls. `memcpy`, parsing, formatting, containers and other generic libc code
should come from mlibc, not become a new native syscall API. Implement mlibc's
native allocation/map/free, logging/fatal, errno/TLS and startup hooks first;
then real pthread synchronization/lifetime, clocks, files and sockets. Compile
compiler-rt builtins from the already pinned source for helpers such as ARM
quad-float operations and x86 128-bit division/half conversion. Establish the
C++ constructor/destructor/guard and stack-canary startup contract; never add
zero-valued canaries or always-success allocation/thread stubs.

The three explicit `aluminos_libc_*` calls require native services: secure
whole-buffer entropy; current owning-thread usable stack bounds excluding guard
pages; and the component image resource path without `/proc` or PID lookup.
Their declared error conventions and output validity are in `aluminos/native.h`.
The TCB layout must match mlibc's pointer/offset convention and all compiled
TLS references; setting only the compiler's TP register is insufficient.

The full LibCoreMinimal archive still contains POSIX process/spawn/signal and
socketpair wrappers, hence those symbols appear in the inventory. They are
unimplemented. Native components must bypass/replace those internal launch and
FD handoff paths with typed calls and move-owned deferred invocations, including
owned response chunks and surfaces. No LibIPC serialized queue, socket bus or
Unix process model is approved by this compile milestone. Parent integration
owns actual native calls, component contexts, scheduler, TLS and boot consumer.
