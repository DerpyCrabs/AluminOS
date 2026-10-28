# Arm Advanced SIMD copy candidate

Private, unmodified algorithm from Arm optimized-routines commit
f5205d212ac67727689176b7fcfaef7864d898a5, string/aarch64/memcpy-advsimd.S.
The verbatim upstream file retains its copyright and SPDX notice. The offered
MIT license is selected; the complete existing upstream/LICENSE applies.
SHA256 provenance is in simd-copy-provenance.json.

Preprocessed on Spark1 in /tmp/aluminos-simd-copy.OIeZCyvT with the accepted
Clang19 binary (SHA2564060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1),
using the same flags as the scalar/fill candidates:

```sh
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang \
  --target=aarch64-none-elf -E -P -x assembler-with-cpp \
  -DWANT_GNU_PROPERTY=0 \
  -D__memcpy_aarch64_simd=aluminos_arm_copy_simd_candidate \
  -D__memmove_aarch64_simd=aluminos_arm_move_simd_candidate \
  memcpy-advsimd.S | sed 's/\.L/.Lsimd_copy_/g' > simd-copy-candidate.s
```

Place upstream/asmdefs.h beside the input. The only changes are private entry
names, disabling the GNU property note, and mechanically prefixing every local
label to avoid collisions when included alongside the scalar assembly. No
algorithm, instruction, threshold or alignment directive was changed.

Both public private names share one leaf entry. The ABI uses caller-saved
X0..X10, X14, V0..V7 and condition flags, preserves X0 as the destination return
value, and uses no stack or calls. No V8..V15 or callee-saved GPR is touched.
Required premises are AArch64 ARMv8-A Advanced SIMD enabled and permitted,
unaligned access permitted, and valid ordinary Normal RAM extents. No DC ZVA,
SVE, FP arithmetic or dynamic dispatch is used. Device memory is excluded.

Host evidence in tests/runtime-performance/simd-copy compares the actual scalar,
SIMD and glibc entries on Spark1 CPU5. All correctness checks passed, but results
include meaningful overlapping-move regressions and only modest copy gains.
This file does not replace production memcpy/memmove or establish guest
instruction admission, context preservation, boot or application acceptance.
