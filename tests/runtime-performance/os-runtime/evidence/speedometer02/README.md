# OS runtime candidate02 result

run.nIkhq1mu, osruntime02 completes480steps/10iterations/16suites at24.74.
Final visible result inspected. This uninstrumented candidate adds cold debug
helpers and source-private lazy getters to mutex/memcmp candidate01. Genuine
Ladybird archives remain byte-identical. Full JSON, QMP input and provenance
retained. Same30known Inferno errors; emptyconfidence; original unverified
harness status remains separate from manual completion.

This is an unpinned historical run, like24.37/24.59 and Linux30.49. Subsequent
host inspection found two CPU classes: CPUs0–4/10–14 max2.808GHz and5–9/15–19
max3.9GHz. Neither QEMU command constrained affinity. This can confound small
cross-run changes; no causal allocation improvement or Linux parity follows
from24.74 alone. Controlled native/Linux measurements must select the same
physicalCPU and retain the host-affinity record. Do not rewrite these results.
