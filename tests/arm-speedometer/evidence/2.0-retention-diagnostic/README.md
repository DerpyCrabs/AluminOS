# Genuine allocator retention diagnostic

run.fMEtMYys / run-1793104860257647056-1093513 /
aarch64-browser-speedometer-1793104890539320876-1093513.
Candidate11 Rust profile, genuine derivative12 GC/libc/bridge counters,
physical StartTest, official unmodified Speedometer2.0 defaults,2GiB RAM.

GC repeatedly runs and reclaims cells. At collection177 livecellbytes fell to
7606288 with7251 cached16KiBblocks. Frg separately reported508035072 bytes slab
backing. These overlap, not additive totals; neither measures all live payloads.
Final failure is again Manifest(Capacity), tables618/2048, request19pages,
3867live anonymous mappings/219216pages/30145cumulative maps. No score.

Source diagnosis found the32768byte frg class holds7objects but reactivation
requires8frees; inactive chunks cannot be reused even when fully freed.
The actualfrg focused reproducer and correction are in derivative13 evidence.
This diagnostic does not change GC policy, benchmark callbacks or workload.
