# Matched Linux working-set control

Diagnostic only. `native-smoke.cpp` is a byte-for-byte extraction of
`toolchains/cxx/libc-working-set/native-smoke.cpp` (SHA256
595da2d53ae1dc66557d4b90dd531b4117d988a82e780d9579254661a36352f7).
`extract-source.py` mechanically regenerates it and rejects an unreviewed source
change. `source-hashes.json` pins the closest working host example and accepted
header archive too. No native cell, loop, touch, check, trace, checksum, or
workload parameter is edited. This preserves 1024 warmup pairs, full reinit,
three 1024-pair samples, full-live-set cache-line touches, ownership and content
validation, 32 cells, and final checksum 14311496671761433851.

Only the build interface changes:

- `host/mlibc/allocator.hpp` names the actual accepted
  `frg::sharded_slab::pool<HostPolicy>` as `MemoryPool`, supplies a static domain
  and thread-local pool via `getMemoryPool`, and uses Linux mmap/munmap. Its
  aligned mapping reserves n+a then trims prefix/suffix exactly like the
  closest `../working-set.cpp`. There is no native mapping/cache/syscall shim.
- Mode 0 calls **public Linux glibc malloc/free**, including for metadata; it
  does not reproduce the native exported frg wrapper. Mode 1 directly calls
  the actual accepted frg pool and is the useful matched allocator control.
  Neither is a general replacement for native guest measurement.
- `host/retention-log.h` preserves textual field encoding using a Linux stdio
  sink outside the measured replay. `main.cpp` forwards the native entry point.

The complete matrix runs sequentially in one process, with one persistent frg
pool/domain, as native does. This differs materially from the older independent
host processes, 65536+ timed pairs, and other warmup/content semantics in
`../working-set.cpp`. Do not attribute their timing difference to the OS.
The host build uses -O3 C++23 and the pinned host compiler; it does not claim
identical native compilation flags, wrapper implementation, or libc/runtime.

## Build and transfer

Build only on Spark1/2. Copy this directory and
`../../evidence/accepted-frg-headers.tgz` into one isolated directory, then run
`bash build-spark.sh`. It uses one serial compiler invocation, checks pinned
Clang SHA4060e277... and accepted sharded_slab.hpp SHAe4d972e7..., and records
compiler, hashes, dynamic dependencies and symbol versions in `provenance.txt`.
C++/gcc runtimes are statically linked. The aarch64 ELF still needs the Linux
loader, libc and libm; required GLIBC versions reach 2.36, suitable for the
Ubuntu24.04 reference. No extra shared C++ runtime transfer is needed.

Binary SHA256:
5086b64388a629214280e832e309449ed79e5114276781b2b6c60b5466d44fbd.
Run `timeout 120 taskset -c 5 ./matched-control > samples.txt 2>run-stderr.txt`
in the intended Linux environment, then `python3 verify.py samples.txt`.
For the existing reference VM, the parent operator handles transfer and execution;
this task did not modify the VM, fixture or process affinity.

## Retained Spark1 sanity run

The above full command ran on Spark1 CPU5; exit status0, empty stderr, all32cells
and96rows validated by `verify.py`, with the exact expected checksum. Raw samples,
validation/medians and build provenance are retained here. At512MiB random/outside,
mode1 median is83.14ns/pair; mode0 is223.86ns/pair. This is host sanity evidence,
not a same-machine/same-VM comparison with native run.ukHblDZW. No test or build
ran on the workstation, no production source changed, and no improvement or OS
cause is established by this control alone.

## Applicable native compiler flags control

`flags-o2/` and `flags-o3/` preserve the original result above and add isolated
builds using -ffreestanding -fno-builtin -march=armv8-a -mno-strict-align
-mno-outline-atomics -fno-rtti -fno-exceptions -ftls-model=local-exec
-ffunction-sections -fdata-sections -DFRG_HAVE_LIBC. Optimization is the only
flag difference between these two builds (-O2 / -O3). Host C++23/Linux headers,
Linux EL0 TLS, host mmap/std::mutex and static libstdc++/libgcc remain explicit;
no MLIBC target or native sysroot is impersonated. `main.cpp` alone is compiled
as an ordinary Linux entry point, then linked with the freestanding diagnostic
object. The script records the actual diagnostic compilation command; it also
spells out assembly, main and link commands for reproduction.

The initial unadapted -O2 attempt is retained in `flags-o2-failed/`: GCC13
libstdc++ hosted math declarations reject -ffreestanding. The successful pair
force-includes `host/hosted-stdlib.h` to enable hosted Linux library declarations
through _GLIBCXX_HOSTED after including its configuration header. Compiler
freestanding semantics remain enabled; both variants use the identical adapter.
This header compatibility measure is an additional environment difference from
native libc++, not an assertion that the complete environments match.

Both full Spark1 CPU5 sweeps pass 32 cells/96 samples and exact native checksum.
At512MiB random/outside, direct frg medians are79.92ns (-O2) and78.62ns (-O3);
1MiB gives11.39ns and11.30ns. Single host sweeps do not establish a robust
optimization gain or explain the remaining native gap. These binaries have not
been run in the reference VM by this task. Their SHA256 values are:

- O2: 42209899ceeae92df3b215899129acbd8372e08050df79df0ecd48e5aa649d90
- O3: 5243a00c04a4e457da1f3bad7fdfa7839909656b52fddf8ad80463dd6092c480

`*.allocator-assembly.txt` extracts the actual linked direct_allocate,
pool::allocate and pool::slab_allocate functions. Full object/linked disassembly,
compiler assembly and symbol tables are retained per successful attempt.
In all three builds direct_allocate is a single four-byte tail branch to the
out-of-line pool::allocate; pool::allocate calls out-of-line slab_allocate.
Consequently default host -O3 has not inlined these allocator routines more
aggressively across this boundary. Slab_allocate is weak COMDAT in all three,
with sizes0x1e4 (original),0x1f0 (matched O2),0x1ec (matched O3). Original stack
frames are80bytes for allocate/slab_allocate; matched variants use32/48bytes.
The original outlined atomic exchange calls __aarch64_swp8_acq, while the matched
-mno-outline-atomics pair emits ldaxr/stxr directly. These are concrete codegen
differences; equivalence with native final linked COMDAT selection is not claimed.
