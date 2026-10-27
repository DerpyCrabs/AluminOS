# Genuine ARM browser activation inputs

This supplies the existing genuine ARM browser archive closure, real mlibc
allocator bridge and pinned resource archive to the parent. The initial freezer check alone does not establish
an ARM executable link or browser runtime success; see the later guest evidence below.

The initial verbal handoff said 60 archives. Both the actual Spark1 inputs-03
manifest and checked-in arm-browser evidence contain **76 unique archives**.
Their ordered name/hash identities match exactly. This freezer preserves all 76,
adds the one genuine AArch64 allocator object, and emits **77 link inputs**; the
resource tar is an additional file, excluded from the link group. No archive was
invented, duplicated or omitted to reach a guessed count.

## Available Spark3 paths

Default root: `/home/crab/Projects/AluminOS-cxx-arm-activation/`.

- `inputs-10/`: current 76 archives; includes fine-section libc, coalesced CoreLoop wakes, native DOM/Speedometer2.0 result observation, and the literal Fontconfig family-query correction. Original `inputs-03/` and `inputs-04/` are retained.
- `activation-01/allocator-bridge.o`: genuine ARM bridge, SHA256
  `092c8fdbe1c3f673544d41a110ff9970b7e51280e63875aa5b1baf283e4f8880`.
- `resources.tar`: unchanged resources, SHA256
  `113fa361647b353fddf55648e16510b2cadc6208c7e02634278efe2299edf7ed`.
- `freeze-check/browser-inputs/`: verified example frozen set.

Original archives/resources remain intact on Spark1 at
`/home/crab/Projects/AluminOS-cxx-arm/{inputs-03,resources.tar}`. Bridge build and
complete compiler-selected header dependency hashes remain in
`/home/crab/Projects/AluminOS-cxx-arm/activation-01/` on Spark1 and in the copied
Spark3 root. Existing refresh-01/02/03 failures and derivatives were not modified.

Run from a complete repository snapshot on Spark3:

```sh
python3 toolchains/cxx/arm-activation/browser-inputs.py INVOCATION/browser-inputs
```

The Python `freeze(output)` API uses the same defaults. Optional
`--archive-root`, `--bridge-object`, `--resources-archive` relocate inputs without
changing expected identities. `activation.lock.json` pins the checked-in ordered
manifest, historical ARM derivative manifest/recipe and actual bridge source.
It verifies these repository source hashes, all archive/object/resource hashes and
recorded archive sizes before copying. Every copied file is rehashed. Destination
must be new or empty; symlink destinations and duplicate/unsafe basenames reject.
All output files, including metadata, are 0444 and the directory is 0555. These
permissions are ordinary filesystem protection, not protection from root/owner
reconfiguration; parent launch authority still owns invocation immutability.

`inputs-manifest.json` describes 78 content files with architecture provenance.
`link-inputs.txt` retains all 76 original archive names in recorded order, followed
by allocator-bridge.o. `provenance.json` identifies architecture `aarch64`, counts,
and the exact checked-in source/lock inputs. Parent owns the archive-count gate
and invocation build integration.

## Genuine bridge build

`allocator.cpp` is byte-identical to
`personality/libc/runtime/bridge/allocator.cpp`; it calls mlibc's actual
`getAllocator().allocate/free`. No libc stub or x86 bridge is used.
`build-bridge.py` runs one compiler process on Spark1 and refuses to overwrite an
existing object. It derives the include/config/compiler flags from the retained
working ARM libc compile command, matching the existing x86 bridge approach.

Pinned compiler executable SHA256:
`4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1`.
Clang 19.1.1, target `aarch64-unknown-aluminos`, existing ARM mlibc sysroot/internal
headers/config, `-mtp=el1`, local-exec TLS, strict alignment, AAPCS, no outlined
atomics, no PIC/PIE, no exceptions/RTTI, freestanding, function/data sections.
Header dependencies and hashes, exact argv/cwd/environment, status 0, ELF AArch64
header/relocations and symbols are retained in `evidence/`. Undefined references
include the real allocator/memory-pool operations, as expected before linking.
No large build was launched; only this single translation unit compiled while
other authorized work used Spark1. No local build/test or original-source change.

## Verification

On Spark3 the actual default source set was frozen to
`freeze-check/browser-inputs`. Readback checked every content hash, exact ordered
77-item link list, 76 unique archives, one resource and all readonly permissions.
A corrupt bridge was rejected before destination creation. Result:
`evidence/freeze-verification.json`. The first smoke invocation failed because a
small recipe-lock copy was missing; its log remains as
`first-freeze-missing-recipe.log`, followed by the successful log. No artifact was
changed to mask that wrapper failure. Parent owns final linking, startup/TLS,
resource mounting, allocator backing and actual ARM guest acceptance.

## Accepted initial ARM render (2026-10-27)

Production inputs-04 (fine libc SHA256
`98d8983670e47bcf993dcb84831a16ce7053b063d2c7261406f4e961b77623c7`)
link successfully and run in Spark3 KVM `run.mzQDKysK`. The ARM stat ABI fix
allows genuine constructors, entry, real HTTPS and the checked visible page.
The diagnostic-05 libc is separate and is not selected by the default freezer.
This is fixture-page startup acceptance, not Google/search/Speedometer.

Production06 additionally changes only CoreLoop.cpp.o in liblagom-webview.a
(SHA256 `a4fdc34ce71c1087747e271ca61a1549da21d8666340fe0f1cfd90d2c6fad1f6`).
Its genuine source, archive preservation and parent-link evidence are under
arm-browser/evidence/wake-06. Google guests with06 proceed to a distinct owned
mapping manifest-capacity failure; they are not accepted rendered Google runs.


Current activation selects inputs11 plus its rebuilt allocator-bridge.o. This
derivative adds exact aligned native mappings through the genuine libc policy;
all allocator-header consumers were rebuilt consistently. All75 non-libc
archives, including entry10 and font09, remain unchanged. The freezer pins the
complete derivative11 source/recipe, selected compiler inputs, archive manifest
and bridge hash; historical inputs10 and activation01 remain retained.
