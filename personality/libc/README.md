# AluminOS C/C++ libc personality

Real upstream AK, LibCoreMinimal, mlibc `libc.a` and compiler-rt builtins now
compile for both native targets. Linking every AK/CoreMinimal object against
the real static dependencies leaves **108 personality-adapter imports and no unresolved
POSIX or compiler-helper symbols** on each target. The link intentionally fails;
no target code has run. See [ADR 0018](../../adr/0018-libc-runtime.md) and the
[frozen parent adapter contract](RUNTIME-ABI.md).

The newer [browser compile milestone](../../toolchains/cxx/BROWSER.md) extends
this to 22 real Ladybird archives including JS/Unicode, Gfx, HTTP and Media,
plus CPU Skia/fonts and SDL. WebGL is explicitly unavailable. The new Gfx/HTTP/
Media links retain 108 personality imports plus 11/2/6 legacy IPC symbols, with
no other unresolved helpers. See [typed service seams](BROWSER-SERVICES.md).
The adapter contract remains unchanged;
these are personality C FFI functions above typed native services, not kernel
POSIX entry points. No runtime execution is established by archive compilation.

## Current runtime recipe

Reuse the existing isolated Spark 2 workspace and pinned downloads. Sync these
files, then prepare the incremental port (never bootstrap over a patched tree):

```sh
rsync -a --exclude=evidence toolchains/cxx/ spark-2:Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/
rsync -a personality/libc/ spark-2:Projects/AluminOS-cxx-entry/recipe/personality/libc/
ssh spark-2 'set -e
  recipe=$HOME/Projects/AluminOS-cxx-entry/recipe/toolchains/cxx
  python3 "$recipe/runtime-prepare.py"
  for arch in aarch64 x86_64; do
    "$recipe/runtime.sh" libc "$arch"
    "$recipe/runtime.sh" builtins "$arch"
    python3 "$recipe/native-audit.py" "$arch" --runtime
    python3 "$recipe/runtime-check.py" "$arch"
  done'
```

Requires the previous archive milestone below. No need to rebuild unchanged
AK/CoreMinimal or C++ archives. `CXX_JOBS` is bounded to 1–8; all compilation
and checks run on Spark 2/3. The four small locked mlibc header dependencies
are the only new downloads; compiler-rt reuses its original cached archive.
The four runtime build directories total about 104 MiB. This is a minutes-scale
incremental build, not the multi-gigabyte browser closure.

The installed target `libc.a` is the actual full configured mlibc static target;
no fake archives, target shared libraries, trap backend or ELF loader are
installed. Optional upstream APIs can return ENOSYS; required VM, thread, FS
and service hooks are unresolved direct native calls. Whole-archive symbol
inventory additionally records unused loader/unwinder references; only the
selected AK/CoreMinimal closure is currently free of those dependencies.
[Runtime evidence](../../toolchains/cxx/evidence/runtime/) preserves the link
failure, archive hashes, ABI checks and TLS layout fixtures. Passing the audit
means this exact boundary was verified, not that a runtime executable linked.

## Historical headers and C++ archive milestone (ADR 0016)

The following records the earlier state and recipe before libc runtime support.
Its statements about absent libc/compiler-rt and rejected full mlibc builds are
historical; the runtime recipe above supersedes them.

Real upstream **AK (38 objects) and LibCoreMinimal (12 objects) now build for
both AArch64 and x86-64**. The installed sysroots contain actual mlibc generated
headers, static libc++/libc++abi and simdutf; FastFloat is header-only. They do
**not** contain `libc.a`, a runtime loader, or implementations of native sysdeps.
Final links fail, as required. This is port preparation, not a working libc,
component, browser or boot result. See [ADR 0016](../../adr/0016-libc-personality.md).

## Reproduce using the existing downloads

All commands that execute build tools run on Spark 2/3 only. From the checkout:

```sh
ssh spark-2 'mkdir -p ~/Projects/AluminOS-cxx-entry/recipe/{toolchains/cxx,personality/libc}'
rsync -a --exclude=evidence toolchains/cxx/ spark-2:Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/
rsync -a personality/libc/ spark-2:Projects/AluminOS-cxx-entry/recipe/personality/libc/
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/native-prepare.py'
ssh spark-2 'set -e
  recipe=$HOME/Projects/AluminOS-cxx-entry/recipe/toolchains/cxx
  for arch in aarch64 x86_64; do
    for stage in headers runtimes deps archives; do
      "$recipe/native.sh" "$stage" "$arch"
    done
    python3 "$recipe/native-audit.py" "$arch"
  done'
```

Substitute Spark 3 if its isolated host tool prefix/download cache is prepared.
`CXX_WORK` defaults to `~/Projects/AluminOS-cxx-entry`; `CXX_JOBS` defaults to 8
and rejects values outside 1–8. The existing private Clang/CMake/Ninja/Meson
prefix from ADR 0013 is required. No apt/sudo, local compilation, system package
changes or QEMU. On a new runner, prepare that host prefix in a new workspace
using the original bootstrap **before** making source edits.

`native-prepare.py` verifies archive hashes, extracts into **native-source/**
only when absent, and applies exact patches (`--fuzz=0`) or checks that the exact
patch is already applied. It never re-extracts over existing port trees.
Unexpected patch state is an error. Original `source/` is left pristine.
Re-running the headers stage installs generated headers and the native contract
header; re-running runtime configuration excludes previously installed libc++
headers so `include_next` cannot accidentally re-enter an old wrapper.

The new downloads total about 67 MiB: LLVM release CMake support and the pinned
simdutf/FastFloat archives. Only the `cmake/` subtree is extracted from the
65 MiB LLVM source archive; no compiler build or full browser closure occurs.
The complete retained investigation workspace measured 1.3 GiB, plus 271 MiB
for a separate clean recipe reconstruction. Target build directories and both
sysroots together measured about 73 MiB. Most actual compiles take seconds to
under a minute on Spark 2; a fresh run also spends time configuring LLVM.

## ABI and implementation boundaries

`sysdeps/aluminos/meson.build` follows the closest Managarm/Keyronex mlibc
header-install examples. It adopts the pinned mlibc `abis/linux` integer values
and LP64 structure layouts as the **C personality's data ABI**, rather than
inventing layouts. These are mlibc source headers, not host Linux headers.
`mlibc_abi=7` is generated. POSIX, glibc-style and BSD library extensions are
available; the Linux option is disabled. No Linux predefined macro, syscall
numbers, trap backend, process loader or Linux kernel headers are selected.
`_GNU_SOURCE` requests library declarations such as `timegm`; it does not make
the target Linux. Any future Rust adapter must translate these C constants and
structures to native services instead of exposing them as the native OS ABI.

ABI checks are build-only under `toolchains/cxx/probe/abi-contract.c`; there is
no first-party architecture dispatch in this personality directory. They check
LP64, 64-bit time/offsets, pthread handle size, stat size/offsets, PATH_MAX and
errno constants, and reject Linux macros. Compiler flags retain x86 no-red-zone
and AArch64 AAPCS64/EL1 TLS. `mlibc.patch` changes its AArch64 inline TCB read to
TPIDR_EL1 for AluminOS; x86 keeps upstream FS:0. The TCB placement formula and
TLS initialization/switching remain parent runtime work. The patch is not a
claim that mlibc startup or its TCB accessor has run; the compiled TLS probe
verifies compiler TLS register selection and the installed public ABI.

`include/aluminos/native.h` declares three direct-call contracts with no
implementations: secure whole-buffer entropy, exact current-thread stack bounds,
and the current component image resource path. They return 0 or a positive
personality errno. No always-success stubs, fake output data or fake archives
are supplied. Full mlibc runtime builds are explicitly rejected by the sysdeps
port until implemented.

The Ladybird patch adds `AK_OS_ALUMINOS`, those three adapters, and uses mlibc's
opaque pthread handle for debug identity. Its narrow `ALUMINOS_ARCHIVES_ONLY`
CMake option builds the actual original AK and LibCoreMinimal source lists,
then returns before unrelated libraries and generators. These archives have no
generated IPC inputs, so no host LagomTools build is needed. Full engine builds
must resume the existing two-stage host tool workflow. Optional backtrace and
cpptrace detection is disabled for this minimal milestone.

The static LLVM runtime configuration keeps pthread support and RTTI, disables
exceptions, localization, filesystem and random_device, and supplies generated
`__config_site`. The simdutf patch removes a proven unused `<iostream>` include;
no algorithm is replaced. This configuration is sufficient for these archives,
not necessarily the complete engine. `libc++experimental.a` is built only to
complete LLVM's normal install rules; it is not linked into the audited closure.
No second unwinder is introduced. Compiler-rt helpers remain unresolved, using
the already pinned 19.1.1 source for the next stage.

CMake static try-compiles are **not link capability tests**. Runtime config
explicitly sets absent `pthread`, `rt`, `atomic`, `gcc`, `gcc_s`, `dl` and `c`
library results false, preventing bogus dependent-library directives. The
pthread **API** is selected from real installed headers; its functions remain
unresolved. Ladybird's upstream flags enable stack protection after the base
flags: both targets require real `__stack_chk_guard` initialization and
`__stack_chk_fail`, not dummy definitions.

## Results and next native work

[Evidence](../../toolchains/cxx/evidence/native/) contains archive SHA256/size/
member architecture, successful archive-build logs, ABI disassembly, raw final
link errors and symbol inventories. Every member of all five audited archives
is the expected native ELF relocatable (110 members per architecture). Neither
sysroot contains shared objects. No runtime execution was attempted.

- AArch64: 187 externally required symbols after subtracting definitions across
  the five archives; **184 are confirmed unresolved by LLD**.
- x86-64: 176 externally required; **173 confirmed unresolved by LLD**.
- The three differences are linker-provided `__dso_handle` and
  `__start___lcxx_override` / `__stop___lcxx_override`; do not implement these as
  libc functions. Each target also has weak `__cxa_thread_atexit_impl` and
  `ak_assertion_handler` references; fallback behavior exists in upstream.

The audit invokes `ld.lld -static --no-undefined --whole-archive` with all five
real archives, no section GC and no unresolved-symbol suppression. It records
link exit **1**; the audit's own success means the expected failure and ABI
checks were verified, not that an executable linked.

Prioritize allocator/string/stdio/errno and TLS/constructor startup, then real
pthread locks/conditions/keys/join, clocks, native entropy/stack/resource-path
calls, descriptor/FS/network wrappers, and compiler-rt helpers. The complete
inventories include POSIX process, signal and socketpair calls retained by
upstream LibCoreMinimal. Their presence is **not authorization to implement a
native POSIX process or serialized IPC bus**. Component launch, response chunks,
image ownership and UI service communication must replace internal process/FD
handoffs with typed calls and move-owned deferred invocations. No LibIPC sources
or transport queues were built in this milestone.

## Pins and licensing

The original [artifact lock](../../toolchains/cxx/artifacts.lock) fixes Ladybird
`197c851802f23cf956800d8dfe5083e18a424490`, mlibc
`18b69d3716ae68e56c6868abbed8abde9040b14b`, LLVM 19.1.1 and host tools.
The [additional lock](../../toolchains/cxx/native-artifacts.lock) fixes:

- simdutf **7.4.0**, commit `7b3f5afcae322391a03736809ef6eea0c2934388`.
- FastFloat **8.1.0**, commit `88b1e5321c6918cbe091afd76728296290668403`.
- LLVM 19.1.1 CMake/runtimes/compiler-source archives (CMake modules only from
  the compiler archive).

All downloads are HTTPS and SHA256 checked; cached original artifacts are
reused. Upstream release/codeload provenance is not an independent source audit.
Ladybird is BSD-2-Clause; mlibc is MIT with incorporated notices; LLVM is
Apache-2.0 with LLVM exceptions. simdutf and FastFloat offer Apache-2.0 or MIT
licenses. Retain their license files and individual source notices; the patches
remain subject to each upstream file's license. The first-party glue and
headers follow the repository's licensing. Complete browser dependency
licensing and source-pin adoption remain later work.
