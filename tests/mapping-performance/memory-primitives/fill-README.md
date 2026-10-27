# General fill and zero measurement

`kernel/src/memory_fill.rs` measures the actual linked C `memset` symbol,
indirectly through a black-boxed function pointer. It began as a baseline for the
general memory subsystem, then compared a separately named pinned Arm routine.
Production now aliases memset to that routine, so the two names in current
source verify the same implementation. Historical private evidence retains
the old-versus-new comparison; there is no workload-specific tuning.

The caller supplies the backend, bootstrap host clock and log emitter. It runs
before foreign startup on the masked owner, matching the copy benchmark's
execution context. A single owned read/write mapping, obtained through
`benchmark_guarded_mapping`, remains live throughout correctness and timing and
is released afterwards. Both ends have absent guard pages. A safe borrowed slice
expresses exclusive access to the retained mapping.

Correctness checks cover every length 0 through 256, plus 511/512/513,
1023/1024/1025, 4095/4096/4097 and 16384 bytes. Each length uses offsets 0 through
15 from both mapping boundaries and values 0, 0xa5 and 0x1ff. Offset zero touches
the exact boundary, including a zero-length destination at the end of the
mapping. Every call checks the returned pointer, requested bytes, and surrounding
0x6d canaries in a 32 KiB boundary window. The 0x1ff case verifies C integer-to-byte
truncation to 0xff. Guard faults expose accesses beyond the mapped boundaries.

Timing covers 64, 256, 4096, 65536, 1048576 and 16777216 bytes, destination
offsets 0, 1 and 3 from an interior page boundary, and values 0 and 0xa5. Each
case performs three warmup trials and 21 measured trials, with
`min(4096, 16777216 / bytes)` calls per trial. Allocation, initialization, logging,
return checks and byte/canary checks occur outside the timed interval. Each
timed call retains a black-boxed result. Full mapping canaries and the filled
range are checked after each trial. These repeated-destination measurements
describe this cache/reuse regime, not universal bandwidth.

The protocol begins with
`AluminOS: MEMORY-FILL BEGIN v=1 guard-pages=true warmup=3 measured=21`
and completes only after release with `AluminOS: MEMORY-FILL PASS v=1`.
Each warmup and measured trial emits one JSONL object with exactly these fields:

| Field | Meaning |
| --- | --- |
| `benchmark` | Always `memory-fill-v1` |
| `implementation` | Always `memset` |
| `bytes` | Bytes filled per call |
| `destination_offset` | Offset 0, 1 or 3 from the interior page boundary |
| `value` | C int argument, decimal 0 or 165 |
| `iterations` | Calls in this trial |
| `trial` | Warmup -3 through -1; measured 0 through 20 |
| `ns` | Elapsed host-clock nanoseconds for all calls in the trial |

There are 864 records: 108 warmup and 756 measured. Existing copy and mapping
records use their own benchmark identifiers; consumers must distinguish them.
Compare distributions within each size/offset/value case and retain raw records.
This scaffolding alone establishes neither a speedup nor a browser performance
claim. Build and runtime verification belong on the remote Sparks environment.

The module has five literal `unsafe` keywords: one function-pointer type, one
external declaration block and three execution blocks (lease-to-slice conversion,
correctness call, timed call). It defines no unsafe function or implementation.
Each execution block documents the narrow ownership, bounds and ABI obligations.

Current candidate comparison uses BEGIN/PASS v=2 and two implementations in
value/implementation/trial order (1728 rows); raw row schema remains memory-fill-v1.
Retained v=1 baseline has864 rows and only the original production memset.
Correctness now additionally covers raw0x100,-256,-1. Exact guarded placements
stop at16KiB; large timed ranges have full canary checks, not exhaustive guard
placement across all64 destination residues.
