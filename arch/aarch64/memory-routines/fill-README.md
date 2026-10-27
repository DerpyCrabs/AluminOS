# Arm general fill candidate

Pinned general fill implementation from ARM-software/optimized-routines commit
f5205d212ac67727689176b7fcfaef7864d898a5, string/aarch64/memset.S.
The upstream source was fetched verbatim from
https://raw.githubusercontent.com/ARM-software/optimized-routines/f5205d212ac67727689176b7fcfaef7864d898a5/string/aarch64/memset.S.
The offered MIT license is selected; source copyrights and the existing complete
upstream/LICENSE are retained. fill-provenance.json records SHA256 hashes.

Mechanically preprocessed on Spark1 in /tmp/aluminos-fill.gakZMYg1 with accepted
Ubuntu Clang 19.1.1 (1ubuntu1~24.04.2), one compiler process:

```sh
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang \
  --target=aarch64-none-elf -E -P -x assembler-with-cpp \
  -DWANT_GNU_PROPERTY=0 \
  -D__memset_aarch64=aluminos_arm_fill_candidate \
  memset.S > fill-candidate.s
```

Run with upstream/memset.S and upstream/asmdefs.h copied into one directory.
The compiler SHA256 is
4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1.
Only the private symbol rename and GNU property-note switch are supplied;
SKIP_ZVA_CHECK is not defined and the routine is otherwise unmodified.

The upstream ABI requires AArch64 ARMv8-A Advanced SIMD. It clobbers caller-saved
Q0 (V0), X1 through X5 and condition flags, preserves X0 as the returned
destination, and does not use the stack. Any caller wrapper must declare the
applicable ABI clobbers. SIMD must be enabled in the execution context.
Unaligned accesses require accessible writable Normal RAM and the platform's
alignment configuration to permit them; this is not a Device-memory API.

For zero fills longer than 128 bytes, the original DCZID_EL0 check remains:
the low five bits must equal 4 (DC ZVA permitted with a 64-byte block), otherwise
the SIMD store path is used. DCZID_EL0 access and any permitted DC ZVA execution
must also be supported without traps in the actual execution context. No forced
ZVA assumption or platform acceptance is implied by retaining that check.

The routine now backs production memset after private comparison, focused
reviews, early instruction admission, guarded tests and final ELF inspection.
Production guest run.Bh0VM1VO passes the matrices; genuine Speedometer completes
24.05 in run.RdzV3kTk and real Google search passes manual review in run.xG90AvQY.
See ADR0101. No browser-score gain is attributed to the primitive.
