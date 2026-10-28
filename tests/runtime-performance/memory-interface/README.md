# Native memory interface checks

Spark2 root: `/home/crab/Projects/AluminOS-memory-interface01`.
Clang19.1.1 SHA2564060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1.
No local compilation/tests. Sources and pinned ABI flags are unchanged between
baseline and interface; only the consumer OS header overlay is added.

- check01/02: direct extern-inline builtin wrappers still emitted external
  memory calls. The codegen acceptance correctly rejected them.
- check03: checked builtins emitted *_chk calls under freestanding semantics;
  rejected, not activated.
- check04: private inline helpers permit explicit intrinsic generation in C/C++
  without emitted helper/public definitions; libc exclusion is byte-identical.
- check05: adds actual execution of target-compiled C/C++ objects on Spark2 Linux.
  Guarded endpoints, zero sizes, return pointers, byte truncation, all overlap
  offsets -32..32 and lengths0..64, and ABI function addresses pass.
- consumer01: unchanged Interpreter.cpp is byte-identical. No engine gain claim.
- skia01: unchanged SkOpts.cpp uses the new interface; direct memcpy relocations
  decrease1463 to4 and text size143380 to66496bytes. These are codegen counts,
  not runtime samples, per-frame timings or a benchmark score.

Full IR, AST debugging output, commands and objects stay remote. Compact result
JSON is retained here. Native candidate osrasterinterface01 completes at31.47
runs/minute; see native01/acceptance.json, original speedometer-result.json,
configuration and actual result.png. All480 steps/10 iterations/16 suites and
960 finite nonnegative timings validate. Raw harness classification remains
unverified; manual rendered/QMP acceptance is recorded separately. Linux30.49
is a retained historical reference with different host affinity/platform libraries.
Both runs have30 known Inferno exceptions. No repeated benchmark or default
artifact promotion was performed.

Compiler references:
- https://clang.llvm.org/docs/UsersManual.html#freestanding-builds
- https://clang.llvm.org/docs/LanguageExtensions.html#memory-builtins
- Pinned Clang19 CodeGenModule.cpp, shouldEmitFunction/isTriviallyRecursive:
  https://github.com/llvm/llvm-project/blob/llvmorg-19.1.1/clang/lib/CodeGen/CodeGenModule.cpp

Same-candidate Google acceptance is in google02/: real HTTPS, rejected consent,
physical search entry/Enter, rendered results and scrolling,32 acknowledged QMP
input batches. The frontend address field remains initial Google URL while the
native observation records the real search URL. Auxiliary network/terminal TLS
diagnostics remain; this is not broad compatibility acceptance. Identity-checked
host stop after inspection leaves the raw lifecycle classified unverified.
google01/ is the distinct timeout before interaction, not a pass.

Linux VM host affinity was restored from raster-native-away01.json to
raster-native-restored01.json. Its fixture is live in runtime/after-raster.xzdcy08a
under /home/crab/Projects/AluminOS-linux-comparison on Spark3; the guest browser
service is active again. Raw native logs stay in the referenced Spark3 run roots
and ignored target/remote-evidence, avoiding large source-history log dumps.
