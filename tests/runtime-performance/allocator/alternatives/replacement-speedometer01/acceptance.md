# Native replacement allocator result

osruntime07@6d734773403b325dac498cb8b211cce17a922c1984762cb54dab4bd04e8b0f38
run.9VqqjsKt completes official Speedometer 2.0 at **27.94**, all 480 steps,
10 iterations and 16 suites, 960x668 DPR1. Spark3 ARM KVM, one vCPU/8 GiB,
CPU5; no perf capture or allocator diagnostic hooks. Physical QMP Start input
and actual final render are retained and inspected. Thirty known Inferno
TypeErrors remain, as in prior runs. The retained result supplies no confidence
interval. The harness's unverified exit remains separate from this manual
acceptance of the actual result JSON and rendered completion.

Only OS/libc/bridge artifacts change; all 74 engine/dependency archives remain
byte-identical. This individual score exceeds retained frg+LTO 26.96 but remains
below Linux 30.49. It is not statistical proof of a precise causal percentage.
Linux compiler/library and host RAM backing differences remain comparison limits.
No default artifact promotion is claimed.
