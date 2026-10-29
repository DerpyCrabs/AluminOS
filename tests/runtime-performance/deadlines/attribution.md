# Diagnostic phase attribution

Both runs: Spark3, 4 vCPUs, 8 GiB, same diagnostic archive and marked fixture,
one physical start after first cold navigation, 10 iterations / 16 suites / 480 steps.
Final screens inspected. Both phase reports are valid with 480 closed intervals.

| Quantity | Baseline | Candidate |
| --- | ---: | ---: |
| Scored lateness, summed seconds | 2062.226 | 2005.320 |
| Unscored lateness, summed seconds | 23.584 | 14.918 |
| Total lateness, summed seconds | 2085.810 | 2020.238 |
| Timer callbacks | 81780.000 | 85746.000 |
| Callbacks starting inside scored phases | 60740.000 | 60686.000 |

Scored total change: -2.76%.

This sums lateness for **all executor timers** intersecting the scored intervals,
not just the 480 benchmark continuation callbacks. Several timers can be late
simultaneously; sums overlap and can exceed elapsed wall time. It is not a
decomposition of the Speedometer score or proof of a causal score improvement.

The unscored reporting window includes loading and pre-start waiting, as well
as gaps between steps. Different physical-start delays make those setup portions
unpaired. Marker/native-observer overhead is present in both diagnostics.

Diagnostic-only scores were 32.11 → 31.9 runs/min. They are excluded
from promotion. The slight decrease is retained rather than selecting a favorable
diagnostic score. Final official scores use the unchanged fixture/frontend and
no phase instrumentation. No perf recorder was used in these runs.
