# ADR 0018: real static libc and compiler builtins behind a personality C FFI

Date: 2026-10-26. Status: accepted for compile/link preparation; runtime untested.
Supersedes the runtime-blocked state of ADR 0016, retaining its source pins and
ABI checks. No kernel, architecture, policy or native service implementation
is part of this change.

## Decision and observed result

Compile the full configured upstream mlibc static target with AluminOS sysdeps,
and upstream LLVM 19.1.1 compiler-rt builtins, for both genuine AluminOS triples.
Reuse the existing AK/CoreMinimal, libc++/libc++abi and simdutf archives. Keep
unimplemented services as hard linker errors. These are real archives, not a
working libc runtime, browser or boot result.

| Target | libc.a bytes / members | builtins bytes / members | Full AK/Core link |
| --- | ---: | ---: | --- |
| aarch64-unknown-aluminos | 23,815,622 / 423 | 363,012 / 281 | exit 1; 108 personality imports, 0 other unresolved |
| x86_64-unknown-aluminos | 23,591,420 / 427 | 219,852 / 165 | exit 1; 108 personality imports, 0 other unresolved |

Seven-archive checks inspect 814 ARM / 702 x86 ELF members. SHA256 manifests,
exact link commands/errors and symbol inventories are in
[runtime evidence](../toolchains/cxx/evidence/runtime/). No shared object is
present in either sysroot. No source is compiled with a Linux predefined macro
or Linux target fallback. Host Linux tools are isolated from target libraries.

## Boundary and early ABI freeze

[runtime-v1.h](../personality/libc/include/aluminos/runtime-v1.h) is **personality
C FFI**, implemented by a Rust/C++ adapter inside personality/libc. It is not
the kernel or native OS service API. The adapter translates fd tables, errno,
Clone/Ioctl and POSIX structures into typed native memory/file/thread calls;
none of those C representations crosses kernel/UI interfaces. Native component
transport remains typed calls and owned handoffs, not LibIPC serialized queues.

[RUNTIME-ABI.md](../personality/libc/RUNTIME-ABI.md) freezes allocation, TLS,
startup, thread-entry and constructor obligations for the parent. The C layout
descriptor is extracted from actual target objects: TCB size144 ARM /152 x86,
keys16KiB, one static TLS module. ARM TPIDR_EL1 = TCB+128; x86 FSbase=TCB. The
linked aligned TLS fixture checks TP+64 / TP-64 for its 64-byte-aligned image;
parent startup must use final ELF TLS alignment, not assume ARM always TP+16.

The port provides upstream-object construction and a readiness gate, not TLS
allocation/installation. Nonzero secure canary and valid TP/stack/TID are required
before gate publication and constructors. Startup priority50 precedes stdio51
and application constructors. Entry vectors come from the personality adapter,
not a Linux/ELF process stack. One fused static image is supported as a contract;
per-component libc global state and unload/recovery semantics remain unproven.

Required allocator, VM, thread and FS operations directly call unresolved
adapter imports. Optional upstream process features (e.g. Fork/Execve) are not
selected and can return ENOSYS. No always-success implementations or invented
result data exist. Fcntl varargs are normalized with explicit command handling;
unknown commands return EINVAL. The parent must implement actual service behavior,
not blanket ENOSYS for required operations. Upstream thread reclamation and
failure rollback require integration work and runtime tests.

## Minimal upstream changes and build recipe

The closest existing mlibc OS sysdeps patterns supply the tag-dispatch shape;
actual ANSI/POSIX implementations remain upstream. `mlibc-runtime.patch`:

- Excludes the ELF runtime loader from the AluminOS static target.
- Supplies startup vectors through the personality FFI while retaining generic
  environment initialization.
- Propagates Clone failure before publishing pthread/TID outputs; upstream had
  discarded that error.

The earlier TPIDR_EL1 patch remains. There is no new first-party architecture
dispatch outside build tooling. Runtime compilation retains x86 no-red-zone /
kernel model and ARM AAPCS64 / EL1 TLS / no outline atomics. Compiler-rt includes
its genuine upstream architecture assembly where selected, not first-party
replacement routines. No sanitizer/profiler/unwinder closure is built.

`runtime-prepare.py` verifies hashes, applies exact patches or checks their
reverse, and refuses unexpected source state. It never bootstraps over patched
trees. It was checked both against the working tree and a separate clean
pre-runtime reconstruction. `runtime.sh` builds actual libc.a and compiler-rt;
it installs no dummy compatibility libraries or loader. A strict build-only
x86 GCC-dialect link driver translates Clang's unknown-OS linker invocation to
LLD, avoiding the ARM host GCC without changing target identity. Meson compiler
sanity links are genuine; no success is fabricated.

Run the [documented commands](../personality/libc/README.md) on Spark2/3 only,
max8 jobs. This run used Spark2 (`spark-a862`). The four runtime build directories
occupy about 104 MiB. Existing 125 MiB bootstrap downloads and later C++-milestone
sources were reused; only four small mlibc wrap dependencies were added. This
is a minutes-scale runtime build, not the full browser dependency closure.
No unchanged AK/CoreMinimal build was repeated. No QEMU or target execution.

## Verification and executable next step

The retained initial full mlibc configuration failure is
`AluminOS runtime sysdeps are not implemented; build headers_only first`.
Focused C/C++ contracts now compile for both targets and the same tests with
`__linux__=1` fail as intended. Existing public ABI and TLS instruction checks
still pass. Target object inspection obtains exact TCB offsets. Disassembly
finds no syscall/sysenter/svc in libc or builtins, and no ARM TPIDR_EL0 in libc.
A standalone real TLS fixture links with --no-undefined and is not executed.
It supplies no fake native/libc definitions.

The runtime audit retains **every AK/CoreMinimal object** with --whole-archive,
then resolves dependencies in a static archive group, without GC or ignored
undefined symbols. Real LLD confirms zero remaining POSIX/compiler helpers,
and reports 108 unresolved personality adapter symbols on each target. Audit
success means that expected boundary was checked; the actual image link fails.
There is no boot entry yet. Linking all libc members indiscriminately is not
required: it would pull unused loader and exception APIs into this static image.

The independent whole-archive nm inventory has 129 ARM / 128 x86 required symbols
plus 1 weak symbol after subtracting definitions. It includes unused __dlapi_*,
Unwind entry points, linker-defined metadata, and ARM __aarch64_sme_accessible.
These do not appear as unresolved symbols in the selected AK/Core closure.
They remain real limitations if future components select those APIs; the result
is not a claim that every upstream libc/compiler-rt API is runnable.

Parent work: implement the personality adapter above typed native services,
wire real allocation/TP/static TLS/secure canary/startup, then link a real entry
and exercise a small AK operation. That executable may use section GC to retain
the relevant closure. Preserve link failures for missing contracts; do not add
a fake provider to obtain an executable. Thread lifecycle, synchronization,
constructors and shutdown require runtime verification before broader engine work.

## Pins, tools, licensing and trust

Original [artifacts.lock](../toolchains/cxx/artifacts.lock) and
[native-artifacts.lock](../toolchains/cxx/native-artifacts.lock) remain authoritative:
mlibc `18b69d3716ae68e56c6868abbed8abde9040b14b`, Ladybird
`197c851802f23cf956800d8dfe5083e18a424490`, LLVM19.1.1, simdutf7.4.0,
FastFloat8.1.0. Host Clang/LLD19.1.1, CMake3.30.5, Meson1.5.2 and pinned Ninja
wheel1.11.1.1 (binary1.11.1.git.kitware.jobserver-1) use the existing private prefix.

[runtime-artifacts.lock](../toolchains/cxx/runtime-artifacts.lock) adds exact
mlibc wrap revisions and SHA256 checks:

- frigg `b9ce1199489f25add06d66c5cc355e2c17dbe027`, MIT.
- libsmarter `f7d061bc37d485418344452c7ceb28d5df3ba85d`, MIT.
- freestnd-c-hdrs `d33711241b46ecb8f2ad33927fcefdcb3ac0162e`.
- freestnd-cxx-hdrs `a6b351e0ab3e74e5789b01fa1447e4cd62373da7`.

The freestanding header packages contain GCC-derived headers with GPL-3.0-or-later
and GCC Runtime Library Exception3.1 notices; preserve per-file notices and
COPYING/COPYING3/COPYING.RUNTIME, rather than assuming an MIT license from mlibc.
mlibc is MIT with incorporated notices; compiler-rt/LLVM is Apache-2.0 with LLVM
exceptions and individual incorporated notices, including architecture assembly.
Ladybird is BSD-2-Clause; simdutf/FastFloat offer MIT or Apache-2.0. HTTPS and
checked hashes establish pinned provenance, not an independent source/security
audit. Host binaries are trusted build tools, never target Linux runtime objects.
