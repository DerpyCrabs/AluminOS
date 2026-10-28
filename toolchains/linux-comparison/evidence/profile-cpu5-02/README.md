# Linux timer profile, separate correction

Same unchanged installed browser and one-vCPU8GiB Linux VM, QEMU pinned CPU5.
Genuine Speedometer2.0 completes29.98, all480steps/10iterations/16suites, with
the same30known Inferno TypeErrors. Result/configuration, WebDriver read-only
collection, guest perf data and QMP screen images are retained.

Guest `perf record -a -e cpu-clock -F99 -g --call-graph fp` collected29214samples.
The verified perf process was stopped with SIGINT after the result appeared;
wrapper exit-15 describes that deliberate stop, not benchmark failure. This is
sampled CPU time, not hardware cycles. The preceding failed hardware profile
is retained separately in ../profile-cpu5-01.

The largest userspace symbol is JS::Shape::invalidate_all_prototype_chains_leading_to_this
(18.19%); exact instruction annotation confirms samples in its dependent chain
walk. Idle is17.72%. Whole-window samples include unscored setup/cleanup and
cannot identify the scored benefit of changing that function. No Ladybird change
is proposed. Native cycle-weighted samples are not directly comparable to these
software samples. Linux uses effective -march=native and libstdc++; native uses
ARMv8-A and libc++19, so this is not an isolated OS comparison. Target30.49 stays.
