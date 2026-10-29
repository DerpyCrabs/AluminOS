# Deadline latency tables

All values below are microseconds; each row has 100,000 samples.

Arm-to-dispatch includes the requested wait. Lateness subtracts it.
Remote values are enqueue-to-owner callback latency. Maxima are empirical.

## baseline

| Deadline / source | Arm p50 | Arm p99 | Arm max | Late p50 | Late p99 | Late max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 µs | 0.720 | 1.136 | 12.400 | 0.720 | 1.136 | 12.400 |
| 50 µs | 51.440 | 51.856 | 692.480 | 1.440 | 1.856 | 642.480 |
| 200 µs | 201.440 | 202.000 | 749.088 | 1.440 | 2.000 | 549.088 |
| 1000 µs | 1004.448 | 1268.096 | 4846.016 | 4.448 | 268.096 | 3846.016 |
| 5000 µs | 5413.376 | 5835.728 | 9000.080 | 413.376 | 835.728 | 4000.080 |
| remote | 2.800 | 2.992 | 95.504 | 2.800 | 2.992 | 95.504 |

## tickless

| Deadline / source | Arm p50 | Arm p99 | Arm max | Late p50 | Late p99 | Late max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 µs | 0.720 | 1.104 | 26.592 | 0.720 | 1.104 | 26.592 |
| 50 µs | 51.488 | 51.552 | 690.720 | 1.488 | 1.552 | 640.720 |
| 200 µs | 201.488 | 201.584 | 756.720 | 1.488 | 1.584 | 556.720 |
| 1000 µs | 1004.176 | 1218.432 | 4714.032 | 4.176 | 218.432 | 3714.032 |
| 5000 µs | 5486.032 | 5824.896 | 9856.944 | 486.032 | 824.896 | 4856.944 |
| remote | 2.992 | 3.152 | 190.832 | 2.992 | 3.152 | 190.832 |

## spin

| Deadline / source | Arm p50 | Arm p99 | Arm max | Late p50 | Late p99 | Late max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 µs | 0.720 | 1.136 | 22.992 | 0.720 | 1.136 | 22.992 |
| 50 µs | 51.376 | 51.488 | 691.808 | 1.376 | 1.488 | 641.808 |
| 200 µs | 201.376 | 201.504 | 786.368 | 1.376 | 1.504 | 586.368 |
| 1000 µs | 1001.408 | 1001.568 | 1102.768 | 1.408 | 1.568 | 102.768 |
| 5000 µs | 5001.408 | 5001.616 | 5125.712 | 1.408 | 1.616 | 125.712 |
| remote | 2.816 | 2.976 | 11.216 | 2.816 | 2.976 | 11.216 |

## Threshold decision

Retain 5,000,000 ns, the largest measured deadline class. Against tickless WFI,
the 1 ms p99 lateness is 218.432 → 1.568 µs and the 5 ms p99 is
824.896 → 1.616 µs. The 5 ms maximum is 4856.944 → 125.712 µs.
The smaller classes have modest percentile changes and similar large outliers;
this is not a claim of improvement in every maximum. Remote p99 is
3.152 → 2.976 µs (original baseline 2.992 µs), with no special remote spin.

Cost: CPU0 records 623.590 seconds in 399,998 finite spins during the
approximately 628-second probe. This is a latency-first choice, not an energy
optimization or proof that 5 ms is globally optimal. Values above 5 ms were not
calibrated. No-deadline waits and waits longer than 5 ms use WFI.

During part of the spin run’s 1 ms class, a diagnostic image was compiled on
host cores 0–3, outside the pinned guest/helper cores. It completed before the
5 ms class; this host-load difference limits strict outlier comparisons.
Host KVM halt polling was not changed.
