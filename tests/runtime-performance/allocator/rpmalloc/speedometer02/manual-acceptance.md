# Allocator confirmation

run.LP78ZvBL repeats the unchanged osrpmallocruntime01 descriptor
6919699127db6a27f4a432e5156a342668d1a96b05895f8b043c297200cee350.
No clock-reader change is in this frozen source snapshot. CPU5, ARM/KVM,
one vCPU,8GiB, scalar copy, no allocator diagnostic hooks or profiler.

Start, active workload and final screen inspected. Genuine pinned Speedometer2.0
completes29.60, all480steps/10iterations/16suites. QMP input and quit, result,
configuration, source/engine provenance and rendered output retained. The same30
known Inferno `_unmounted` errors remain. Automated status is kept unchanged;
this records manual verification separately. First candidate run was29.43;
this confirms a promising gain over the retained28.49 mimalloc build, not a
large statistical study. Linux30.49 remains unmet. All74 engine/dependency
archives are unchanged; improvements and experiments remain OS/interface-only.
