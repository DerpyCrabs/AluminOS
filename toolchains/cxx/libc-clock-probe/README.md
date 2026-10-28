# Opt-in native libc clock envelope probe

Entry: `extern "C" uint32_t aluminos_libc_clock_probe()` in native-clock.cpp.
Investigation only; no production source, builder, clock, allocator or trusted
interface changed. Read HACKS.md and closest libc-working-set/native-smoke.cpp
first; retention-log.h is copied byte-identically from the existing OS logger.
Parent owns native flag integration/guest run and matched Linux VM measurements.

The shared native/Linux source calls actual public
clock_gettime(CLOCK_MONOTONIC). It records256 consecutive back-to-back pairs,
then measures loops of1/8/64/1024/32768 clock calls, three repeats each. Each
loop is bracketed by two additional clock calls, explicitly reported. Timestamps
are stored in a32768-timespec scratch array; status branches occur inside loops,
but timestamp conversion, range/overflow/monotonic checks, checksum computation
and logging occur after timing. Pair measurements likewise gather all512 calls
before checking/logging them. The allocation occurs before timing and a volatile
write to each scratch cache line physically populates the full buffer before
any measurements. All paths after successful allocation free it. A volatile
checksum sink plus logged checksum makes recorded timestamps compiler-visible.

Every successful clock result must have nonnegative seconds, nanoseconds in
[0,1000000000), and fit unsigned64-bit ns. All recorded calls are nondecreasing
across the whole diagnostic; each loop body's times must lie between its two
envelope reads. Equal times are allowed. PASS is emitted only after all checks.

Raw rows include absolute first/final timestamps, elapsed delta, count/repeat,
and checksum. No clock overhead is subtracted and no allocator/application
speed is inferred. Loop deltas include clock calls, loop/status branching,
scratch stores, and the timing envelope. Pair deltas represent reported clock
timestamps, not an independent cycle measurement of either call. External
scheduling, cache state, timer granularity and native versus Linux clock
implementations can differ. The probe does not prove why native1024-pair
allocator timing differs from Linux; it supplies the missing envelope control.
No optional cold-memory sweep is included, keeping this bounded and focused.

Failure codes:1 scratch allocation;2 pair call status;3 pair timestamp validity;
4 pair monotonicity;10 start clock status;11 body clock status;12 final status;
13 envelope validity;14 envelope monotonicity;15 body timestamp validity;
16 body monotonicity/bounds. Failure logs include the exact status. Error paths
stop the diagnostic; there are no intended faults or direct CPU register reads.

## Reproduce on Sparks

Linux host adapter/main and tiny host-only LibcLog declaration are self-contained.
They implement only the log sink; all clock calls use host glibc. Run
`./run-host-spark.sh` on Spark1. It verifies pinned Clang19 SHA
4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1, compiles one job
with -O2 -std=c++23, and runs on CPU5 with15-second bound. Host output uses the
standard buffered fputs adapter; no logging occurs inside clock envelopes. Native log sink remains the existing allocation-free ABI.

Native compile-only:

    export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-closure15-normal01/work/host/usr/lib/aarch64-linux-gnu
    python3 compile-native-spark.py /home/crab/Projects/AluminOS-closure15-normal01 compile01

Use a fresh output directory. This verifies the same compiler hash and actual
allocator.cpp CDB flags, removes old output/dependency switches, and compiles
only the new source. It does not touch an archive or accepted input. Native and
host flags/clock implementations differ; they are recorded, not assumed matched.

Native Spark2 compile01 is warning-free; evidence/native-compile01 contains
command, build log and source/object hashes. Final Spark1 host run passes all256
pairs and15 loop cells; evidence/host-final03 contains all raw data/provenance.
Remote artifacts retained in Spark2:/home/crab/Projects/libc-clock-probe01/ and
Spark1:/home/crab/Projects/libc-clock-probe.mCuz3Ibr/. No build/test ran locally.

Source SHA2569a5a998418da23e83d4c52c43e3214d88b940a95136737920bde37cf534c89d3.
Logger SHAb9a465666ae48b391af4993d9e5014be19989cb7e1c6996220a4f44c65efcb1a.

## Retained preparation correction

A metadata-only rerun exited141 because `set -o pipefail` observed ldd's SIGPIPE
from `ldd --version | head -1`. It stopped before compilation/execution; partial
provenance is retained in evidence/host-failure02. The script now records full
ldd output, and final host run passes. Earlier preliminary host evidence predates
scratch prefaulting and is not the final source measurement.
