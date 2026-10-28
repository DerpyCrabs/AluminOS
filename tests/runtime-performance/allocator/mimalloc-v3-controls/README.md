# Statistics-disabled follow-up — not adopted

Fresh Spark1 directory /home/crab/Projects/AluminOS-mimalloc-v3-controls01.
Same pinned sources/compiler, -O2/armv8-a, private allocator API, CPU5 and
16-cell matrix as ../mimalloc-v3/. This run explicitly defines MI_STAT=0
(v2) and MI_STATS=0 (v3). All32 processes/96 samples completed successfully.
The previous default-statistics run remains separate and unmodified.

V3's major medium/large-working-set regressions persist. Small cells are close;
disabling statistics is insufficient to justify a native port. No conclusion
about v3 with different ISA/build settings or other workloads is implied.
JSON process headers disambiguate v2/v3; the legacy CSV backend string does not.
Exact raw timings, commands, source/binary hashes and medians are retained.
No native guest or browser score is claimed.
