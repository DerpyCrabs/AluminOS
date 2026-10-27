# Arm scalar copy candidate

Upstream ARM-software/optimized-routines commit
f5205d212ac67727689176b7fcfaef7864d898a5, string/aarch64/memcpy.S and asmdefs.h.
Use the offered MIT license; complete upstream LICENSE and source copyrights
are retained. The generated assembly is mechanically preprocessed, not tuned
for a benchmark. The original provides memcpy and memmove semantics together.

Preprocessed on Spark1 in memory-routines.PWQEf2vY using accepted Clang19.1.1:

```
clang --target=aarch64-none-elf -E -P -x assembler-with-cpp -DWANT_GNU_PROPERTY=0 \
  -D__memcpy_aarch64=aluminos_arm_copy_candidate \
  -D__memmove_aarch64=aluminos_arm_move_candidate \
  -D__memcpy_aarch64_sc=aluminos_arm_copy_candidate_sc \
  -D__memmove_aarch64_sc=aluminos_arm_move_candidate_sc memcpy.S > candidate.s
```

Compiler absolute path:
/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang
with LD_LIBRARY_PATH set to the sibling host/usr/lib/aarch64-linux-gnu directory.
Compiler SHA2564060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1.
Private aliases preserved the old production implementation during comparison.
Production memcpy/memmove now resolve to the pinned routine; see ADR0100 and
tests/mapping-performance/memory-primitives for private and production evidence.
The wrapper puts all aliases at the start of their own aligned text section.
No optional SIMD, SVE, MTE, DCZVA, PAC or BTI enforcement is required; BTI hint is
backward-compatible. The existing Normal-memory/SCTLR.A=0 contract permits the
unaligned loads. Device accesses remain separate volatile APIs.
