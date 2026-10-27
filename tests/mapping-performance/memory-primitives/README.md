# Actual-symbol memory copy comparison

`kernel/src/memory_primitives.rs` runs inside the existing mapping benchmark,
before foreign startup on the caller's masked initial owner stack. It compares
the linked `memcpy` and `memmove` symbols with the separately named
`aluminos_arm_copy_candidate`. The retained private-candidate run compares the original production symbols.
Current source overrides both production symbols with the pinned routine; its
three names intentionally resolve to the same algorithm. Inspect the final ELF to confirm their identities and indirect `blr`
calls: `black_box` function pointers deliberately prevent ordinary constant-size
copy substitution, but final machine code remains the verification authority.

Two live RW mapping leases, each 16 MiB plus 8 KiB, are allocated before any
timing. Correctness reference storage uses two 8 KiB vectors. All mappings are
fully initialized before timing and explicitly released after the experiment.
No allocation, serial logging, content verification, or mapping operation occurs
inside a timed loop. Timer calls bracket the loop; timer and indirect-call costs
remain included. Each iteration copies the same region: these are repeated-region
measurements, not a claim of cold-cache or streaming bandwidth.

Correctness checks cover every length 0 through 256, plus 511/512/513,
1023/1024/1025 and 4095/4096/4097. Disjoint copies vary both offsets independently
from 0 through 15 and check the return pointer, unchanged source, and the entire
destination reference including canaries. Memmove checks self-copy and offsets
1/7/15/16/63 in both directions, with all base offsets 0 through 15, against an explicit saved-source byte oracle using opaque indices. The candidate
participates in both sets. Disjoint cases additionally test exact starts and ends
of guard-bounded mappings for lengths 0..256 and thresholds through 16 KiB.
Backward overlap is not independently exercised adjacent to a faulting guard.

Timing sizes are 64 B, 256 B, 4 KiB, 64 KiB, 1 MiB and 16 MiB, with source and
destination offsets `(0,0)`, `(1,0)` and `(1,3)`. Each cell runs three warmups
(`trial=-3..-1`) and 21 measured trials (`trial=0..20`), each containing
`min(4096, 16 MiB / size)` calls. Content, return pointer and destination canaries
are checked after each timed trial; the complete source is checked after the
matrix. The timed memmove cases are disjoint; overlap is correctness-only.

Output uses `MEMORY-PRIMITIVES BEGIN/PASS` markers and independent JSONL records
with `benchmark="memory-primitives-v1"`. Existing `native-mapping-v1` records
remain independently classifiable. Retain raw samples; summarize measured
trials with median and nearest-rank p95 for each implementation/size/offset
cell, reporting total nanoseconds and iterations rather than hiding call costs.

For a Linux reference, port the identical sizes, offsets, iterations and timer
envelope, resolving libc symbols through `dlsym` and recording their resolved
addresses and owning library. Disable compiler memory builtins and LTO in the
harness, inspect indirect-call disassembly, and use matched guest resources on
the same host. Allocate and pretouch outside timing. This native experiment
alone establishes neither Linux parity nor a contribution to Speedometer;
that requires the matched reference and an unchanged full browser rerun.

Unsafe budget in this module: one unsafe function-pointer type, one
`unsafe extern` declaration block and four
unsafe execution blocks (exclusive lease-to-slice conversion, disjoint call,
overlap call, and timed call). There are no unsafe functions or unsafe impls.
All raw views remain bounded by retained exclusive leases and all calls use the
same C ABI. The candidate must implement both memcpy and memmove semantics.

Comparison caveat: the Rust opaque-argument wrapper spills/reloads arguments and
uses BLR, whereas the Linux C wrapper uses a volatile function pointer and an
indirect tail branch. Dimensions and timer envelopes match, but those call paths
are not instruction-identical. Keep that overhead in small-copy/fill results;
do not attribute a few nanoseconds entirely to the underlying libc routine.
