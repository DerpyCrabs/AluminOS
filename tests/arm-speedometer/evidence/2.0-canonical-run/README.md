# Incomplete native Speedometer2.0 run

Spark3 KVM run.lhh9mwig, invocation run-1793099119961931142-29254,
guest aarch64-browser-speedometer-1793099146140556132-29254.
Pinned inputs10, unchanged official2.0 root, default10iterations/16suites/480steps.
Candidate6 ledgers4096,8MiB initialowner,4MiBworkers,2MiB mappingguard,2GiB RAM.
Canonical4KiB verifier enabled alongside static2MiB bootstrap leaves.

Images are actual QMP guest screendumps converted on Spark3. Start clicked by
physical QMP input; EmberJS Debug18/480 and Angular26/480 visibly reached.
This record is progress evidence only; no completed result or score yet.

The run later reached Flight46/480 and began the next iteration, then aborted
on TLS FailedToGetCurrentTime after the board's fixed300second launch-age check.
The original failure is in failure-tail.txt. Parent stopped the stalled QEMU
with SIGTERM; this is a failed run, not deadline completion or acceptance.
