# 0013: Native C/C++ cross-build entry for Ladybird

Status: implemented entry harness; **blocked native sysroot, no AK archive or
browser acceptance**. Evidence: 2026-10-26, isolated Spark 2. Basis: commit
`16708a44dad79aff130fd1b28d8fa34910277f0e` with the owner's active display work.
Only `toolchains/cxx/` and this ADR belong to this implementation.

## Decision

Use one LLVM 19.1.1 compiler/LLD toolchain for both native targets. Bootstrap
host executables into a private prefix on Spark 2/3, with checksummed source
archives and a bounded download/build scope. Existing runners both have Clang
18.1.3 / CMake 3.28.3 and no Ninja; the entry installs no system packages.
Private versions are Clang/LLD 19.1.1 (Ubuntu
`1:19.1.1-1ubuntu1~24.04.2`), CMake 3.30.5, Ninja wheel 1.11.1.1 and Meson 1.5.2.
Exact source pins, artifact hashes, license/trust notes and runnable commands
are in [the entry README](../toolchains/cxx/README.md) and
[artifact lock](../toolchains/cxx/artifacts.lock).

Choose mlibc's new-OS sysdeps model, with a dedicated `aluminos` branch and
native direct-call implementations, plus **static libc++ / libc++abi and
compiler-rt builtins from LLVM 19.1.1**. Do not use musl/Linux syscall wrappers,
Linux runtime binaries, ld.so, or mlibc's demo sysdeps. The pinned mlibc revision
is `18b69d3716ae68e56c6868abbed8abde9040b14b`; that choice is for implementing
the missing ABI, not evidence that this mlibc already supports AluminOS.
No libc implementation or target libc++ configuration is supplied in this entry.

Ladybird evaluation source is
`197c851802f23cf956800d8dfe5083e18a424490`. This is the historical evaluation pin. See the
[current migration](../toolchains/cxx/current/README.md), porting-layer/design documents,
runner policy and ADR 0009. Follow the upstream two-stage host-tools/cross-build
example in `Meta/Lagom/BuildFuzzers.sh` and `Meta/Lagom/CMakeLists.txt`.
Do not fetch/build the full vcpkg/browser closure before the ABI exists. The
candidate remains provisional pending IME backport and both-target validation.

## Compiler contract

CMake system is **AluminOS**, processors `aarch64`/`x86_64`, triples
`aarch64-unknown-aluminos` and `x86_64-unknown-aluminos`. Clang accepts these
unknown-OS triples and emits ordinary ELF relocatables; it is not a patched
upstream AluminOS driver. `__aluminos__` is explicitly defined by the toolchain.
No Linux macro or target triple is used. SystemV ELF OSABI=0 is generic ELF,
not a declaration of Linux compatibility.

Both targets use freestanding LP64 little-endian C ABI, C++23, no C++ exceptions,
static relocation, local-exec TLS, unwind tables and no implicit stack protector.
These entry flags apply to every eventual target dependency/runtime rebuild:

- x86-64: baseline x86-64 SysV ABI, `-mno-red-zone -mcmodel=kernel`, FP/SSE
  calling convention. Parent must preserve required FP state across scheduling
  and interrupts. The high-half code model matches the current image; a future
  low-address *data heap* for GC does not imply moving code out of that range.
- AArch64: baseline ARMv8-A AAPCS64, `-mstrict-align -mabi=aapcs -mtp=el1
  -mno-outline-atomics -mcmodel=small`. Normal hard-float/ASIMD ABI, 16-byte stack
  alignment, no Linux EL0 TLS assumption or host CPU tuning. The small code
  model requires linked image spans within its addressing range. Parent owns
  FP/ASIMD initialization and context preservation.

Only Clang builtin headers and explicit target sysroot paths are searched.
Libraries/includes/packages are target-rooted; programs are host-only, with
an explicit host `LagomTools_DIR` import. pkg-config searches only the selected
sysroot. CMake uses static-library try-compiles and disables module scanning
(the selected source subset uses headers). Shared target libraries are disabled.
Final linking requires explicit native libraries: `-nostdlib -static
--no-undefined`; no success claim may be based on archive creation alone.

## Measured boundary

`entry.sh bootstrap` succeeded on Spark 2. `entry.sh probe all` returned **1**.
It configured the AluminOS CMake platform for both targets and compiled a real
C ABI/TLS/FP object for each. Static assertions reject Linux macros, hosted
mode, non-LP64 and wrong endianness. Object inspection shows EM_AARCH64 and
EM_X86_64. ARM emits `mrs x8, TPIDR_EL1` and TLSLE relocations; x86 uses FS:0,
TPOFF32 and stack adjustment rather than a red zone.

Both unchanged upstream translation units (`AK/Base64.cpp`,
`Libraries/LibCore/AddressInfoVector.cpp`) were actually submitted to Clang for
both targets, and each failed identically:

```text
AK/Platform.h:270:18: fatal error: 'unistd.h' file not found
  270 | #        include <unistd.h>
```

Independent mlibc Meson headers-only configurations for both architectures fail:

```text
meson.build:330:1: ERROR: Problem encountered: No sysdeps defined for OS: aluminos
```

[Raw evidence](../toolchains/cxx/evidence/) retains exact compiler commands,
statuses and disassembly. No upstream archive, target libc, runtime link or boot
was produced. Native sysroot directories remain empty. Copying Linux headers
or making `unistd.h` stubs would conceal the missing contract, so this is the
intentional stopping point. An initial harness run hit missing C++ module
scanner and an object suffix assumption; these were corrected before collecting
this evidence. Full `archives` mode is supplied as a continuation entry, not
reported as tested. Shell syntax was checked on Spark 2. No local build/test,
Spark 1 use, QEMU, agents, commits, kernel edits or policy changes occurred.

Bootstrap needs about 125 MiB of unique compressed inputs. The investigation
retained roughly 850 MiB including duplicate apt downloads, extracted sources,
host tools and small build directories; no multi-gigabyte closure was built.

## Minimal next work (parent personality and boot integration)

1. Define the C ABI and mlibc `sysdeps/aluminos` selection/install rules, including
   `abi-bits` types, errno values, `stat`, timespec, socket layouts, pthread
   objects and feature configuration. Then install **generated headers** using
   mlibc's headers-only stage into each native sysroot. `unistd.h` needs actual
   `sysconf(_SC_PAGESIZE)` semantics, not a compilation placeholder. Existing
   demo ABI links and its no-op/free/stub implementations are not a port.
2. Establish TLS before libc: pin TCB layout and TLS image/zero initialization,
   allocation/alignment and per-thread errno. Critical inspected mismatch:
   `options/internal/aarch64-include/mlibc/thread.hpp:11` hardcodes
   `mrs ..., tpidr_el0`; compiler `-mtp=el1` does **not** rewrite inline assembly.
   An AluminOS branch must use TPIDR_EL1 while preserving/validating mlibc's
   `TP + 0x10 - sizeof(Tcb)` convention. x86's accessor reads FS:0; set FS base
   and its self pointer. Current kernel has no agreed C TLS startup contract.
3. Provide real allocation/free/map/unmap, log/panic/scoped exit, clocks,
   thread/once/wait/wakeup and file/descriptor primitives. The pinned mlibc API
   uses `Sysdeps<T>::operator()` (e.g. `AnonAllocate`, `AnonFree`, `TcbSet`,
   `ClockGet`, `Read`, `Write`, `Open`, `Close`, `FutexWait`, `FutexWake`). Those
   names are libc contracts; implementations must call native services, not
   issue Linux traps. No no-op free, fabricated thread or silent success.
4. Build static compiler-rt builtins; build mlibc and install the real headers
   and `libc.a`; configure libc++/libc++abi for this sysroot with static-only,
   exceptions off and a real pthread backend. Generate libc++ `__config_site`.
   Provide new/delete, guards, constructors/destructors and scoped termination.
   mlibc's demo `__dlapi_enter`/process-stack startup must be replaced/adapted to
   the fused image startup; no dynamic Linux loader. No second unwinder may be
   introduced casually: Rust's existing unwind proof does not establish C++
   boundary recovery. Missing symbols must remain link failures.
5. Add `AK_OS_ALUMINOS` and actual StackInfo/Random/platform branches, then
   target simdutf 7.4.0 and FastFloat 8.1.0 plus host LagomTools. Known later
   source blockers (inspection, **not subsequent measured compiler errors**):
   `AK/Random.cpp` has an unknown-target static assertion requiring a CSPRNG;
   `AK/StackInfo.cpp` otherwise uses base=0/size=~0, invalid for GC. Supply exact
   owning-thread stack bounds. Port LibCore System/Process without Unix process
   launch. Run the actual upstream AK/LibCoreMinimal archive targets, then
   resolve all required symbols in a native image and exercise initialization.

POSIX stays inside the C/C++ personality. Native UI/WebContent/RequestServer/
ImageDecoder communication must use typed direct calls or deferred move-owned
invocations and completions. No LibIPC serialization queues, socketpair bus,
FD transfer or internal response pipes are authorized. Parent integration owns
component contexts, owned buffer/surface handoff, scheduler and boot consumer;
this toolchain entry supplies none of those by implication.
