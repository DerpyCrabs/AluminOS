# ADR0114: explicit memory-operation semantics in the native libc interface

Status: focused C/C++ checks and native ARM/KVM Speedometer acceptance pass.
Candidate remains explicit; default artifact selection is unchanged.

The native closure uses Clang19 freestanding mode, which disables recognition of
ordinary C library calls. AluminOS already supplies conforming memcpy, memmove
and memset and admits Normal-RAM/ASIMD accesses for the C/C++ closure (ADR0103).
Explicitly exposing these supported operations through libc headers allows
constant-sized operations to become loads/stores without changing callers or
algorithms. Hardware/firmware access remains outside this compilation profile.

The opt-in string.h overlay includes the original sysroot header, then defines
GNU extern-inline wrappers through private always-inline builtin helpers. Clang19
suppresses a directly self-referencing builtin wrapper as trivially recursive;
the separate helpers avoid that rule without macros that rewrite callers' names.
The wrappers must emit no public or helper definitions. Taking &memcpy and
qualified std::memcpy continue to identify the original ABI symbol. Variable
sizes can fall back to the existing out-of-line primitives. Libc implementation
and ABI-only compilation are excluded; no global hosted-mode/builtin flag changes.
No feature changes to exception, TLS, stack, calling convention or ISA admission.

The direct-wrapper attempts were rejected because they retained calls; checked
builtins were rejected because Clang emitted *_chk dependencies. Current helpers
pass native-target C/C++ IR/object checks and guarded host execution: endpoints,
zero sizes, return values, truncated fill bytes, overlap and symbol identity.
These are not guest execution claims. The real unchanged JS Interpreter.cpp is
byte-identical, while Skia SkOpts.cpp reduces memcpy call-site relocations from
1463 to4 and .text from143380 to66496bytes. Counts do not establish runtime gain.

The isolated raster builder uses actual GN commands and pinned Clang19, verifies
all12112 original prepared Skia files against the inherited manifest before and
after compilation, and rebuilds all541 archive members with four jobs. Ladybird
sources are not edited. All75 other archives, allocator bridge and resources
remain byte-identical to the retained osrpmallocruntime01 parent. The inherited
incomplete-audit limitations remain visible. Full per-object commands/source
hashes are bundled separately; only compact results are kept in source history.

Candidate osrasterinterface01 descriptor:
d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c.
Native run.hILEMg3B completed official Speedometer2.0 at31.47 runs/minute,
10 iterations/16 suites/480 steps. All960 Sync/Async values are finite and
nonnegative; the arithmetic mean agrees with the actual inspected result screen.
The retained Linux reference is30.49 (+3.21% for this candidate). Both have30
known Inferno exceptions; this is not a clean compatibility pass or an isolated
kernel comparison. Native QEMU threads use CPU5; historical Linux was unpinned.
No default artifact promotion. Compact evidence: tests/runtime-performance/
memory-interface/native01/. Full raw logs stay remote and in ignored evidence.

References: Clang UsersManual freestanding-builds; Clang LanguageExtensions
memory-builtins; llvmorg-19.1.1 CodeGenModule.cpp shouldEmitFunction and its
isTriviallyRecursive guard. Exact links and evidence locations are retained in
tests/runtime-performance/memory-interface/README.md.

Same-candidate run.VXj8pywh accepts actual Google HTTPS consent, search submission,
results and scrolling with32 acknowledged physical QMP input batches and inspected
screens. Native observation reports the real search URL. Raw harness remains
unverified after the deliberate host stop; initial run.2XBk7Sce timeout is separate.
Default recipe rollout remains separate from this explicitly selected artifact.
