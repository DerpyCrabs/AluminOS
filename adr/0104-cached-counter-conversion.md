# ADR0104: exact cached counter conversion

Status: implemented; focused host checks and real ARM Google/Speedometer execution passed.

The actual ARM guest PC sample places substantial cycles in wide integer
division and the bootstrap delay loop. The sample includes unscored waits;
these percentages are not a predicted Speedometer gain.

The existing ARM GenericTimer already retains an authenticated stable CNTFRQ.
Retain a reduced rational TickScale alongside that frequency. Counter-to-nanosecond
conversion remains exact floor arithmetic: checked u64 multiplication/division
handles common ratios, with the original exact u128 domain as fallback. Zero
frequency and unrepresentable results retain their existing errors. There is
no approximate reciprocal, change of epoch, clock-rate assumption, VM detection,
or change to counter ordering, timer ownership, interrupts or waiting policy.

Deadline conversion keeps the existing constant-denominator ceil implementation.
The candidate cached ceil method is not used by ARM: the host matrix found
regressions at non-integral ratios. x86 time implementation remains unchanged.

Exhaustive boundaries and one million random pairs match the u128 oracle on
Spark2 with pinned Rust. Integrated platform checks and source policy pass.
The new module forbids unsafe code; existing ARM unsafe count is unchanged.
Guest timing, certificate/time behavior and full benchmark results remain
separate acceptance requirements. See tests/time-performance/.

ARM run.V3BSgWtL passes rendered Google HTTPS/search/scroll. CPU5 run.C2h7TGVY
completes Speedometer2.0 at24.87, all480steps, unchanged30known Inferno exceptions.
This combined change does not establish a causal score improvement or Linux
parity. Linked heap search/refresh frames are128/80bytes; actual128MiB owned
heap growth passes. Evidence: tests/runtime-performance/heap-time/.
