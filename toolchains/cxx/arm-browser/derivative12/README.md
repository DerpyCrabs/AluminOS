# ARM diagnostic derivative12: genuine GC and allocator retention

Prepared after run.gWD2XSAH hit Manifest(Capacity) at144/480 with3872live
anonymous mappings /225239pages /29340lifetime maps, despite only620/2048
hardware tables. This derivative observes genuine retention; it does not change
collection thresholds, force GC, trim caches, modify benchmark JS, increase
capacities or alter timeout policy. No active freezer/activation lock changed.

## Diagnostic records

`AluminOS-retention gc` is emitted once after each real completed sweep using
its existing live/collected cell and byte totals, empty-block count and root
container size. Cached-block count sums existing CellAllocator BlockAllocator
cache vectors without allocation or extra object graph traversal. `block-bytes`
is the real HeapBlock size. Completed/deferred counters are owner-thread-local;
cell/root/cache values describe the current heap. Deferred attempts log only at
power-of-two counts with current deferral depth. Collection and post-GC work
remain otherwise unchanged; completed means the sweep has completed.

`AluminOS-retention frg` reports aggregate allocation/free counts, created/freed
bytes and current backing bytes for actual slab, large and overaligned paths.
It logs at power-of-two total backing allocations and frees, including cleanup
of a failed overaligned allocation after successful backing creation. Counters
use relaxed atomic operations; different fields are concurrent snapshots, not
one transactional equality assertion. Slab backing is retained by the genuine
pinned allocator; no new slab reclaim was added.

Bytes are `mapping.extent_size`, NOT raw malloc-request bytes. In accepted
aligned-map policy11, map_aligned already rounds extent size to4096. Large
extents also include header/alignment offset; slab extents are256KiB. GC live
cell bytes exclude separately allocated payloads; GC cache blocks and libc slab
backing can describe overlapping layers and must not be summed. Kernel owned
physical-page aggregates remain a separate observation and include allocations
outside these instrumented frg paths.

## Allocation-free logging

Both sites use source/include/retention-log.h: a1024-byte stack buffer, fixed
literal field names and bounded integer conversion. No printf, dbgln, String,
container allocation, allocator lock or timing query is used. Existing
aluminos_libc_v1_LibcLog scans a bounded C string and routes to diagnostic/output
console byte writes. Generated record_backing has exactly one direct call:
LibcLog; evidence/counter-disassembly.log proves this. Its compiled frame is1088
bytes. GC logging also uses this same header; existing collection allocation
behavior remains part of genuine GC. No guest ABI export or unsafe block added.
Logging overhead is diagnostic and does not establish benchmark performance.

## Consistent genuine rebuild and preservation

Base: frozen Spark1 inputs11; original sources and all76 archives unchanged.
Copied source includes genuine Heap.cpp plus derivative11 allocator.cpp,
allocator.hpp, bridge and runtime header, and genuine frg sharded_slab.hpp.
Only optional policy backing hooks and diagnostic accounting were added. No
class layout changes. The exact new header dependency scan selects50libc TUs;
all50 select BOTH modified allocator.hpp and modified frg header. All50 rebuilt
using pinned ARM compiler/sysroot/TP/ABI flags and accepted fine sections.
The bridge also consumes both headers and was rebuilt.34libc members differ;
all unselected members are byte-identical. The ARM stat member is unchanged;
actual stat-header SHA256 remains
61af8c4e29869270e982f4ae586d8e0c0fd54f8654286ec9e2491338204a0ed3.

Only genuine Heap.cpp was rebuilt in liblagom-gc.a. All its other members and
all74 other archives remain byte-identical. Source/recipe/compiler/header pins,
full scan/compile commands, statuses, exact member hashes and preservation
records are in evidence/. Full objects, dependency files and disassembly remain
Spark1 /home/crab/Projects/AluminOS-cxx-arm/refresh-12.

## Frozen closure and adoption API

Spark1: /home/crab/Projects/AluminOS-cxx-arm/inputs-12

Spark3: /home/crab/Projects/AluminOS-cxx-arm-activation/inputs-12

Adopt the new libc, GC archive AND rebuilt bridge together:

| Artifact | SHA256 |
| --- | --- |
| libc.a | b4162b224ca54a5e65793ef734334e7273aad21fff0fc350198933b4a460dbfc |
| liblagom-gc.a | 87d3e1b87b508cf02bc66ed5201e105152cd49cad4ce94ccfc497354acf7d7db |
| allocator-bridge.o | 0c1cbffabd15c66cae27c4ef47f62c69e5a758cf11cc687a272d99021b1c55e4 |
| inputs-manifest.json | 3ae2e580bc2cbb7609c9852470e04e80931e291a23d6fbb10fd5a12b9dc9621c |

recipe/prepare.py reproduces the isolated Spark1 compilation/package from
inputs11, recipe/verify.py checks exact header/member/raw-call invariants, and
recipe/deploy.py copies the base11 closure on Spark3 and replaces exactly these
artifacts with pinned files. Historical inputs11 provenance is retained;
inputs12 provenance is explicit and files are read-only. No kernel or active
lock edits. Parent owns adoption, final-link/stack checks and actual guest
counter interpretation; no guest or fabricated allocator was executed here.
