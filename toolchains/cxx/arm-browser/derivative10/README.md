# Genuine ARM Speedometer 2.0 observation entry derivative10

This compiles the parent's unchanged current browser-entry source, containing the
user-requested Speedometer2.0 completion observation, into one genuine AArch64
entry object. No observer logic, benchmark callback, entry source, activation lock
or Engine09 source/archive was edited by this derivative task. No mock benchmark,
benchmark execution or score is claimed.

Ready immutable inputs:

- Spark1: `/home/crab/Projects/AluminOS-cxx-arm/inputs-10`.
- Spark3: `/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-10`.
- Entry archive SHA256:
  `8ec46aa647267c1add5de65cd8a8a94ac69dd29699f24c72dda16e5d0e8d0e53`.
- Ordered 76-archive manifest SHA256:
  `f15600e8fcc84fe8d05a1971fef34b05b507cd60da56dd2da8421190dde1ee27`.
- Snapshotted parent entry.cpp SHA256:
  `c23e8ef0372f7e959297027845030090d47416f58e23359c58f14454f18aa633`.

## Exact bounded derivation

`prepare.py` follows derivative07's working genuine entry compile recipe. Baseline
is inputs09, whose complete manifest SHA256 is checked before compilation:
`7ebd6b2faea967542db2978762157931db60f33689d4c6ca429e37892acf1ab4`.
The one compiled translation unit is source/entry.cpp, using the adjacent genuine
entry.h snapshot. source.lock.json checks both before compilation. The unchanged
pinned retained refresh03 compiler command and LLVM19.1.1 binary are hash checked.
The retained target spelling is **aarch64-unknown-aluminos**, preserving the closest
accepted derivative07 flags: real ARM sysroot/Ladybird headers, `-mtp=el1`,
local-exec TLS, AAPCS, strict alignment, no outlined atomics, no exceptions,
function/data sections and freestanding compilation. Dependency output flags only
add the retained entry.d. Compiler and exact argv/cwd inputs are recorded.

The resulting ELF is AArch64 and exports aluminos_browser_entry_v1_observe.
llvm-ar replaces only entry.o in libaluminos-browser-entry.a; actual member
inventory is exactly one entry.o before/after. preservation.json retains both
member hashes, all76 baseline/output archive hashes and the sole archive delta.
The75 other archives, including Engine09 in liblagom-webview.a, remain byte-identical.
Original inputs09 is rehashed afterward and preserved. No whole-browser rebuild,
archive concatenation or duplicate member was introduced. Compilation was one
process on Spark1, below the maximum8 jobs, with no local build/test.

`retain-provenance.py` hashes all910 compiler-selected input files from entry.d,
plus clang++, llvm-ar, llvm-readelf and llvm-nm. Logs, source pins, dependency
manifest, exact object/archive, symbol/header evidence and preservation records
are retained under evidence/. Actual build directory remains
`/home/crab/Projects/AluminOS-cxx-arm/refresh-10` on Spark1; its recipe remains
`/home/crab/Projects/AluminOS-cxx-arm/derivative10-recipe`.

## Deployment and scope

`deploy.py ARCHIVE MANIFEST` runs on Spark3 and refuses an existing inputs10
output. It checks the exact new manifest and archive pins, checks the entry's
baseline hash and all75 remaining identities, then copies existing inputs09 and
replaces only the entry archive. It rehashes originals and the new archive set.
Actual deployment recheck confirms all76 hashes, files0444 and directory0555.
The same readonly modes are verified on Spark1. deployment.json and
deployment-check.json retain the actual destination identities.

The entry snapshot's kind1 native DOM gate observes
`#summarized-results.selected` and a nonempty result number before the parent's
fixed read-only extraction. The parent source records the Speedometer2.0 result,
measurement list and actual iteration/suite/step data; this task merely compiles
those exact bytes against genuine pinned headers and libraries. No host
simulation establishes that gate's runtime behavior. Parent owns activation-lock
adoption, native guest observation, captured result validation and acceptance.
