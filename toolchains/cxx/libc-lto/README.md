# Isolated libc full-LTO experiment

The three existing OS runtime04 translation units can be compiled as full LLVM
bitcode and materialized by pinned LLVM 19 `ld.lld -r --lto-O3 --threads=2`
into an ordinary AArch64 ELF relocatable object. No source transformation,
archive replacement, engine change, runtime execution or acceptance occurred.
Builds ran only on Spark2, one compiler at a time. No local build/test ran.

`probe.py` uses the original normal01 compilation database and the runtime04
allocator.cpp, ANSI stdlib.cpp and global-config.cpp. It follows the
`os-runtime-profile/build-trial.py` flag extraction and source-parent include
ordering; only `-flto=full` is added to compilation. ARMv8-A, `-mtp=el1`,
`-mno-strict-align` and the remaining original target flags are retained.
Compiler and linker hashes match `arm-browser/evidence/tool-lock.json`:

- clang++: `4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1`
- ld.lld: `450e6d6733bcabacc2c8b9687d2c1b1f9ad55371ac4a3729d2283f7de0624aa6`

Absolute tool paths, complete commands, original compilation records, source
hashes and all dependency hashes are retained under `evidence/`. Output objects
and bitcode remain on Spark2 in `/home/crab/Projects/AluminOS-libc-lto01`.
The non-LTO reference links the three existing runtime04 objects with the same
pinned linker. It does not recompile a different baseline.

Public defined symbol names and nm types exactly match the original three-object
union. Readelf type, binding and visibility also match the baseline relocatable.
Five repeated weak COMDAT definitions coalesce as expected; they remain weak.
See `symbol-verification.json`; no duplicate-symbol workaround was applied.
The global-config constructor still has one 8-byte `.init_array` entry with an
ABS64 relocation to `_GLOBAL__sub_I_global_config.cpp`. The 0x230-byte pool TLS
section (alignment 8), and two 8-byte conversion-state TLS sections (alignment 4)
remain; local-exec TLS relocations and TPIDR_EL1 accesses remain present.
These static checks do not prove TLS initialization or constructor behavior in a
running guest.

`malloc` and `free` lose calls to `getAllocator`, `getMemoryPool`, and
`mlibc::globalConfig`. TLS/config guard operations become inline. The frg pool
allocate/deallocate calls remain. malloc grows from 20 to 47 instructions and
free from 21 to 51; call-count reduction therefore is not a performance result.
The complete relocatable disassemblies and focused call lists are retained.
Full LTO uses the existing compile `-O2` and linker LTO optimization level 3.

This is a feasible packaging mechanism for a later OS-only candidate, not a
production candidate. Combining archive members changes archive extraction
behavior and must be assessed against the complete libc and unchanged engine
closure before integration. No existing archive was modified, and no archive
or runtime acceptance is claimed here. Cross-TU inlining may duplicate checks
and grow code; native guest measurement remains required before selecting it.

## Integrated native candidate (2026-10-28)

The isolated probe above has now been integrated into the opt-in trial builder
with `--boundary-lto --allocation-fastpath`. Before replacing the three archive
members, the builder verifies the public defined symbol union, binding and
visibility and materializes ordinary ELF; it never places LLVM bitcode in the
freestanding closure. All 74 Ladybird/dependency archives remain unchanged.

`osltosmoke01` in run.7qNQm8xK passes all468 allocation samples, debug logging,
calloc/realloc/alignment APIs and the four modes' actual cross-thread content/free
checks (these are gated by overall PASS, not separate log markers). Evidence:
`tests/runtime-performance/allocator/evidence/lto-native01`. The guest was stopped
after the allocator smoke; this is not Google/search acceptance. Affinity was
applied after the smoke, so its nanosecond timings are diagnostic, not a controlled
CPU5 comparison. Constant-only run.nau8Gj1S is retained separately.

The combined production candidate osruntime05 contains no diagnostic hooks.
run.WMpmUxec completes26.96/all480steps with30known Inferno errors; actual
finalrender and configuration are in tests/runtime-performance/allocator/evidence/
lto-speedometer01. Default accepted inputs remain unchanged.

## Allocator-inclusive opt-in closure

`--allocator-lto` additionally requires `--mimalloc-replacement --boundary-lto`
(and the replacement's existing fastpath/constant-facade requirements). It extends
the same materialized unit to exactly six inputs: the three libc units above,
mimalloc `src/static.c`, replacement `initialize.cpp`, and
`bootstrap-services.cpp`. Each input is compiled both ordinarily and with full
LTO using the same flags, including diagnostic flags when requested.

The three original libc members remain in the parent-derived archive until
materialization and successful checks. The three new allocator members first
enter as ordinary objects. The builder compares the exact public symbol names,
nm types, readelf types, bindings and visibility against the six ordinary input
objects and their baseline relocatable. Only after all checks pass does it
remove each of the six distinct members once and insert one ordinary ELF
relocatable. Bitcode stays outside the archive. `boundary-lto.json` records all
six source/object/bitcode hashes and symbol evidence; `os-derivative.json` records
`allocator_lto` explicitly.

The existing 50-consumer rebuild and changed-member skip logic remain in force;
all engine/dependency archive hash checks remain in force. Allocator readiness,
ownership and allocation policy are unchanged. Without `--allocator-lto`, the
existing three-input boundary-LTO path retains its original materialization
point. This source change has not been built or tested locally. Spark2 build,
archive verification and native guest acceptance remain required; no new
performance or runtime acceptance result is claimed here.
