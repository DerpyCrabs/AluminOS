# Corrected clock/interface benchmark

run.Qthnenh9, unchanged non-diagnostic osrpmallocruntime01 descriptor
6919699127db6a27f4a432e5156a342668d1a96b05895f8b043c297200cee350, with corrected
clock-reader/foreground-publication kernel source. CPU5 ARM/KVM,1vCPU8GiB,
scalar copy, no allocator/clock test hook or profiler. All74 engine/dependency
archives remain unchanged. Actual Start, running workload and final29.25 screen
inspected;3QMP inputs, normal acknowledged QMP quit,480steps/10iterations/16suites,
no timeout. Original automated unverified status is retained separately.

The same30 known Inferno exceptions remain. Result29.25 is below the allocator-
only29.43 and29.60 runs, and below Linux30.49.15/16 suite total means are slower
than the29.60 run, predominantly Sync time; no browser gain is claimed. Preact
improves. comparison.json retains every suite and phase mean. GC observations
also differ (1182 completed collections versus1232/1252 in allocator-only runs);
that correlation does not establish a cause. The lower standalone clock cost
is not evidence of a benchmark gain. Keep this as an unaccepted working-tree
experiment pending targeted investigation, not a promoted performance baseline.
