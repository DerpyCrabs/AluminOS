# Optional heap bitmap index candidate

Integrated safe numeric accelerator (guest acceptance pending) in `kernel/src/heap_index.rs`. The bitmap
remains authoritative. This module creates no backing authority and adds no
synchronization or IRQ/SMP execution contract. The closest existing index is
ADR0102's free-extent AVL tree (`kernel/memory/src/frames.rs`); this candidate uses
a fixed-shape tree instead, because heap occupancy already lives in 64-unit words
and every possible split must remain allocation-free without extent slots.

API and integration contract:

* `Shape::new(capacity_units)` checks representable bounds (16-byte units).
* `node_count()` specifies caller-owned `[Node]` storage. Only internal nodes
  occupy storage; leaves derive directly from authoritative bitmap words.
* Bootstrap: `static NODES: [Node;8191] = SHAPE.all_free()` constructs summaries
  in static initialization for the initially zero 8 MiB bitmap. `all_free` is
  intended for const/static use; calling it at runtime returns a large array.
* Growth: reserve/resize `Vec<Node>` to `node_count()` outside the heap lock,
  fill with `Node::EMPTY`, then `rebuild(&mut nodes, &used)`. Metadata allocation
  failure can reject preparation before publication. Neither initialization nor
  publication of the index grants authority to backing memory.
* `find(&nodes, &used, base, layout)` returns the exact first-fit byte offset
  without mutation. Units round `max(size,1)` upward, alignment is absolute
  `max(layout.align(),16)`, matching the current heap. Base must be unit-aligned,
  as actual page-aligned heap regions are. Invalid arithmetic returns `None`.
* After the caller marks/clears bitmap units `[first,first+count)`, call
  `refresh(&mut nodes, &used, first/64, (first+count).div_ceil(64))` while still
  under the existing heap lock. All mutation paths must refresh, including
  allocation and deallocation. There is no allocation in query/update.
* The exact shape, bitmap slice length, summary slice length and synchronization
  are caller invariants. Wrong lengths/ranges assert before update; stale nodes
  are a logic error, so never expose/use an index during a bitmap-only mutation.
  A matching `find` is followed by infallible bitmap marking and range refresh;
  failed `find` changes neither bitmap nor summaries. Existing region order and
  GlobalAlloc zeroed/realloc semantics belong to the unchanged parent allocator.

Summaries store maximum/prefix/suffix free lengths as three u32 values (12 bytes).
Queries search left, boundary-crossing, then right. Fully free subtrees use one
alignment calculation. Too-short subtrees are pruned. Touched ranges refresh iteratively bottom-up, recomputing each touched parent
once per layer, in O(touched words + tree depth). Propagation stops when an entire
layer remains unchanged. Query recursion is unchanged; updates use no recursion. Arbitrary alignment
can force backtracking across many nodes; worst-case logarithmic queries are not
claimed.

Metadata beyond the existing bitmap:

| Region | Words | Internal nodes | Bytes |
|---|---:|---:|---:|
| 8 MiB | 8,192 | 8,191 | 98,292 |
| 32 MiB | 32,768 | 32,767 | 393,204 |
| 140 MiB single region | 143,360 | 262,143 | 3,145,716 |

Tree shapes round leaf capacity to a power of two, so splitting 140 MiB among
existing regions can cost less than treating it as one region. No transient
metadata arrays are used by rebuild/query/update. Native optimized Spark 2
`-Zemit-stack-sizes` records recursive search frames of144 bytes and a single
iterative refresh frame of96 bytes. Maximum query recursion is14 frames at8 MiB
and19 at140 MiB, giving principal recursive-frame totals2016/2736 bytes, excluding
callers or panic paths. Refresh previously used128 bytes per recursive frame
(1792/2432 bytes); those measurements remain in the before evidence. The static
bootstrap initializer test frame is80 bytes: it does not place the98,292-byte
array on its runtime stack. Actual linked kernel stack frames and
guest execution remain parent integration checks, not established by this host
fixture.

## Focused verification (Spark 2 only)

Isolated run directory: `/tmp/aluminos-heap-index.V5j23oME` on `spark-2`.
Pinned compiler `nightly-2026-10-26`; native aarch64, at most two build jobs.
No local build or test was run.

```
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=2
rustc +nightly-2026-10-26 --edition=2024 -O -Zemit-stack-sizes \
  --test tests/heap/index/tests.rs -o tests-opt-bin
./tests-opt-bin --test-threads=2
python3 tests/heap/index/fixture.py
rustc +nightly-2026-10-26 --edition=2024 -O \
  tests/heap/index/benchmark.rs -o benchmark-bin
taskset -c 0 ./benchmark-bin > matrix-pinned-cpu0.csv
```

Six tests pass:210,000 mixed allocation/free operations across7 capacities and
12 seeds, exhaustive4,096 twelve-bit patterns with size/alignment/base variants,
256 arbitrary fragmented maps including390-unit cross-boundary free runs,
overflow/shape/const initialization edges, a real static8 MiB initializer, and rebuilding previously nonzero padding.
The independent model enumerates every candidate unit. Read-only find failure
and successful queries preserve bitmap equality; incremental summaries are
periodically compared with a complete rebuild.

`fixture.py` extracts current production `units`/`next_bit`/`mark`/`reserve` into a
standalone baseline only in the disposable snapshot. Evidence retains that
baseline and source hashes. The60-cell cost matrix covers8/32/140 MiB; free,
75% occupied prefix,64-unit holes, alternating units, full occupancy; and four
size/alignment pairs. Every cell asserts exact baseline/index offset equality.
Timings include successful mark/free plus both summary refreshes for the index,
and mark/free for the baseline. Failed requests are read-only queries. A final rebuild-only correction clears previously nonzero padded nodes; the
query/update code measured by the matrix is unchanged. These
are short native numerical microbenchmarks, not guest/browser speedup evidence.
CPU0 pinning was added after the initial unpinned matrix showed migration-related
variance on this heterogeneous host; both matrices are retained. Small/early
allocations have substantial fixed-cost regressions. Misaligned holes can also
make aligned no-fit searches slower than the original scan. Parent should weigh
these tradeoffs against the actual guest workload; this candidate makes no
universal speedup or GlobalAlloc integration claim.

Representative CPU0-pinned measurements (nanoseconds per pair/query). Before
is the original recursive refresh; after is iterative refresh. Baseline values
are from the after run; host frequency/cache variation still applies.

|140 MiB case|Baseline|Index before|Index after|
|---|---:|---:|---:|
|75% occupied prefix,16 B / align16|101,316|527|265|
|Completely free,16 B / align16|13|448|211|
|64-unit holes,16 B / align4096, no fit|378,215|700,847|706,771|
|Full bitmap,16 B / align16|148,175|7|9|

`matrix-pinned-cpu0.csv` retains the before matrix;
`matrix-iterative-cpu0.csv`, `tests-iterative.txt`, and
`stack-sizes-iterative.txt` retain the final iterative results. The six tests
passed again after the update algorithm changed. Query placement and metadata
layout are unchanged. Both small early-allocation and misaligned no-fit
regressions remain visible.

No aggregate score is computed: these intentionally different workloads
have no justified weighting against the actual guest trace.
