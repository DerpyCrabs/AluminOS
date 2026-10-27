# Genuine ARM aligned allocator policy derivative11

The accepted Speedometer2.0 guest failed with physical OOM at 122/480 steps.
The pinned frg sharded allocator falls back to `size + alignment - 1` backing
when its policy lacks map(size, alignment). The parent implemented the owned
native aligned allocation ABI; this derivative connects the genuine mlibc policy
without changing frg, GC, application allocation sizes, fonts or browser code.

## Source change and contract

The isolated `mlibc/allocator.hpp` overlay declares the two-argument policy map.
The genuine allocator.cpp overload calls
`aluminos_libc_v1_AnonAllocateAligned(size, alignment, &ptr)` and retains the prior
`__ensure` failure policy. The original one-argument map and unmap remain; unmap
uses the genuine existing AnonFree(ptr, size). Frg's own aligned_map_policy branch
therefore records its page-rounded requested extent size, rather than adding an
alignment-sized over-allocation. No replacement allocator or host stub is used.

Parent public runtime header bytes are pinned at
`e520ee14c95fc07d3e5dd937964fd18134eae093b501e2b1ae043e08ae3176e2`.
Historical libc-include and original mlibc source trees remain untouched. The
patch, original source pins, full source snapshots and source.lock are retained.

## Consistent compiler selection and preserved ABI

On Spark1, pinned LLVM 19.1.1 and accepted ARM `-mtp=el1` commands first ran
compiler-generated dependency scans for all **431** retained libc translation
units. Exactly **50** consume allocator.hpp; all 50 were rebuilt against the
same declaration/concept, preventing mixed aligned_map_policy specializations.
The genuine allocator bridge was rebuilt against that same header. Four worker
maximum was coordinated with the other agents; no local compilation occurred.

Accepted fine04 function/data sections, ARM target/sysroot/TP, native ABI and
thread flags remain. The original accepted custom sysdeps/glue sources are
selected by the same mapping if needed; neither consumes allocator.hpp here.
No old libc-include baseline is modified.

Focused stat provenance in `evidence/stat-abi-provenance.json` records:

- sys-stat.cpp is not an allocator header consumer; its accepted fine04 member
  is byte-identical before/after.
- The actual ARM sysroot abi-bits/stat.h hash is
  `61af8c4e29869270e982f4ae586d8e0c0fd54f8654286ec9e2491338204a0ed3`.
  This shared header contains both architecture branches; every selected command
  targets aarch64-unknown-aluminos, with no x86 macro override, selecting the
  ARM128-byte stat branch. The new include overlay contains only allocator.hpp
  and the public runtime header and cannot replace stat headers.
- Every overlapping accepted fine04 consumer command has identical common flags
  after removing only new overlay/dependency-output/diagnostic-color options.
  Actual stat-header consumers and compiler-selected dependency hashes are listed.

## Compile witness and limits

The genuine ARM policy witness statically requires aligned_map_policy for the
actual base and derived policies and instantiates the real pool allocation path.
Its disassembly calls the real two-argument map with size4096/alignment262144,
and the real unmap with the unchanged size4096. Actual allocator object
relocations call AnonAllocateAligned and the existing AnonFree. No fake function
implementation, host libc allocator or stand-in export is linked or executed.
This is a compile/relocation witness, **not** runtime exact-lease or guest success.
The parent must verify those properties with the real native ABI and guest.

## Artifacts

Spark1: `/home/crab/Projects/AluminOS-cxx-arm/inputs-11`.
Spark3: `/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-11`.

- libc.a SHA256:
  `4aa3e2bb9ffa23ecc36de31479eecf90d07a53d556c6e38eb0846d5cf794abbd`
- allocator-bridge.o SHA256:
  `12395c72a2cd8e239f0c838db86ff8bec5348372d7cbc744bd3cdc5c0c233f82`

**Adopt both libc and the new bridge together.** Of the 50 rebuilt libc members,
49 differ; rebuilt unistd.cpp is byte-identical. All nonselected members and all
75 other archives (including accepted entry10/font09) are unchanged. Complete
member hashes, before/after archive identities, dependency selection, compiler
inputs, witness disassembly and deployment records are retained in evidence.
Full scan/compile commands, logs, objects and .d files remain on Spark1 at
`/home/crab/Projects/AluminOS-cxx-arm/refresh-11`.

Reproduction: run recipe/prepare.py on Spark1; recipe/finalize.py then refreshes
only copied package metadata so historical inputs10 provenance is not mislabeled
as inputs11. recipe/deploy.py copies inputs10 plus the pinned libc/bridge to a
new Spark3 inputs11, followed by the same metadata finalizer. Original artifacts
are retained and packages are frozen after checks. No activation locks or
existing runtime/kernel/entry/Engine sources were edited; no commits created.
