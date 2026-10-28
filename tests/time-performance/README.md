# Cached tick conversion: exactness and host math cost

`main.rs` directly includes the production `TickScale` source and compares both
rounding directions against the original public functions' u128 formulas.
Validation covers every input/frequency pair in 0..=512, inputs 0..=65536 for
13 selected frequencies (including zero), all power-of-two neighborhoods,
64-bit product and output overflow boundaries, and 1,000,000 deterministic
xorshift input/frequency pairs. Both values and errors must match.

The matrix measures conversion arithmetic on a Linux aarch64 host, with opaque
inputs and frequencies and an opaque output. Each cell contains seven measured
trials of 200,000 conversions, with no allocation or logging inside the timed
loop. Scale construction is outside timing. Small inputs start at 1,234,567;
large inputs start at u64::MAX - 1,000,000; both add i % 1024. The original
formulas retain their constant billion operand/divisor, as in production.
There is no warmup exclusion, CPU affinity, or host isolation. Durations include
loop overhead and conditional dispatch. Large inputs intentionally exercise
wide fallback and overflow results; cached conversion can regress there.

This is a math microbenchmark, not a clock API benchmark, guest measurement,
or Speedometer score claim. In particular, an idle-delay-heavy whole-window
profile does not establish an application speedup from reducing division cost.
No IRQ, polling, wait, counter-read ordering, or deadline policy is changed.

## Retained run

`evidence/spark2.txt` contains the pinned compiler identity, oracle PASS, and raw
CSV samples. Run on spark-2 (spark-a862), Linux
7.0.0-1019-nvidia, aarch64, using nightly-2026-10-26 (rustc commit
76456a688bc0ed897fa23a677d4ddb5b3fdb575a). One rustc invocation, one codegen
unit, CARGO_BUILD_JOBS=1; no local compilation or testing.

Reproduce from the repository root on the runner:

```sh
CARGO_BUILD_JOBS=1 ~/.cargo/bin/rustup run nightly-2026-10-26 rustc \
  --edition=2024 -C opt-level=3 -C codegen-units=1 \
  tests/time-performance/main.rs -o /tmp/time-scale
/tmp/time-scale
```

Source SHA256 at the retained run:

```text
d6c8505c808cc73642fccb3109db8fa5fe9f7e3d98cf2659c308af9ac8308302  kernel/platform/src/tick_scale.rs
0b8ed922ae046b4350efeafa8ef09e50c8677d12e6042c5f65048f246a297624  tests/time-performance/main.rs
```

Selected medians below are nanoseconds/conversion, original / cached. These
host samples report observed cost, including regressions; they are not a
prediction for guest behavior.

| Hz | input | floor original / cached | ceil original / cached |
|---:|:---|---:|---:|
| 1,000,000 | small | 3.25 / 0.98 | 3.25 / 1.88 |
| 1,000,000 | large | 8.71 / 0.90 | 3.22 / 4.74 |
| 19,200,000 | small | 3.00 / 2.94 | 3.23 / 2.17 |
| 19,200,000 | large | 8.04 / 8.04 | 3.23 / 7.82 |
| 24,000,000 | small | 3.00 / 2.93 | 3.24 / 2.15 |
| 24,000,000 | large | 8.06 / 8.04 | 3.22 / 7.81 |
| 62,500,000 | small | 2.99 / 0.94 | 3.23 / 1.37 |
| 62,500,000 | large | 8.57 / 0.88 | 3.25 / 1.41 |
| 1,000,000,000 | small | 2.77 / 0.81 | 3.27 / 0.80 |
| 1,000,000,000 | large | 8.23 / 0.81 | 3.25 / 0.78 |
| 18,446,744,073,709,551,557 | small | 2.13 / 1.33 | 3.25 / 7.69 |
| 18,446,744,073,709,551,557 | large | 4.31 / 4.30 | 3.19 / 10.12 |
| u64::MAX | small | 2.09 / 1.36 | 3.22 / 7.65 |
| u64::MAX | large | 4.31 / 4.30 | 3.19 / 10.09 |
