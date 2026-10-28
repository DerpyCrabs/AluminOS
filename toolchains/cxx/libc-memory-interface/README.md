# Opt-in native memory interface

Consumer-only `string.h` overlay for the pinned Clang19 toolchain. Enable with
`-DALUMINOS_MEMORY_BUILTINS=1 -I<overlay>` only in an admitted ordinary-Normal-RAM
C/C++ consumer. No global flags, hosted-language semantics, public ABI symbols,
Ladybird source, benchmark source or hardware access contract changes.

The standard declarations come from the real native sysroot via include_next.
GNU extern-inline wrappers expose memcpy/memmove/memset through private inline
helpers and explicit Clang builtins. The helpers work around Clang19's
trivial-recursion guard, which suppresses direct extern-inline wrappers around
their own builtin. Qualified C++ calls and address-taking retain the public ABI;
no helper or libc definition may be emitted. Dynamic sizes can retain the
accepted out-of-line implementation. Libc implementation/ABI-only headers are
excluded so compiling a primitive cannot recursively call its own wrapper.

`check.py` in tests/runtime-performance/memory-interface uses the actual pinned
native C/C++ ABI and sysroot headers. It verifies intrinsic generation, absence
of emitted helper/public symbols, unchanged excluded-libc code, guarded memory,
return values, byte truncation, overlapping moves and function-pointer identity.
Execution is a Spark2 Linux service model using the target-compiled objects;
it is not native OS execution. Failed approaches remain remote and distinct.

Actual unchanged consumer probes: JS Bytecode/Interpreter.cpp is byte-identical;
Skia SkOpts.cpp removes most fixed-size memcpy calls. Do not infer an end-to-end
score from code generation. The intended improvement is the OS compiler/library
interface, not a new raster algorithm or benchmark-specific path.

`build-raster.py <fresh-output> <id>` rebuilds all541 members of the pinned
raster archive with four jobs on Spark2. It verifies all12112 prepared Skia files
against the inherited source manifest before/after compilation, uses actual GN
commands and pinned Clang, and leaves all75 other archives plus allocator bridge
byte-identical to osrpmallocruntime01. Full command evidence remains in the
candidate bundle. Packaging is not guest acceptance or default promotion.

Integrated acceptance: osrasterinterface01 completes native ARM/KVM Speedometer2.0
at31.47, with actual Google HTTPS search/results/scroll verified separately using
the same candidate. See tests/runtime-performance/memory-interface/ for original
metrics, configuration, captures and comparison limits. The isolated builder is
reproducible; production/default recipe rollout is not implied by acceptance.
