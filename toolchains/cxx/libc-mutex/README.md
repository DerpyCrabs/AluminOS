# mlibc uncontended mutex candidate

Review candidate only; not integrated into the browser closure or kernel.
No Ladybird source changes. Baseline source was read from Spark2 normal01:
`/home/crab/Projects/AluminOS-closure15-normal01/work/native-source/mlibc/options/internal/generic/threads.cpp`.
Its SHA256 is `a7497b58bd8d89a24e8831347e62d282acc80ef73979c602e852de2e93725e40`.
The project pins mlibc revision `18b69d3716ae68e56c6868abbed8abde9040b14b`;
this hash covers the actual prepared normal01 source, including port changes.
`upstream-thread-types.hpp` preserves its associated type declarations for review.

`prepare.py` verifies the full source hash and unique replacement before generating
`candidate.patch` and baseline/candidate function includes. The sole production
change removes `mutex_waiters_bit` from successful acquisition of an unlocked
mutex in `thread_mutex_timedlock`. `thread_mutex_lock` delegates to this function.
Trylock, recursion, error checking, timeout conversion, atomic memory orders,
contended waiter marking and wake-all are unchanged.

## Progress argument

The waiter bit denotes a conservative possibility of blocked waiters, not a waiter
count. A contender seeing an owned mutex atomically sets that bit before it can
park. If setting it races with unlock, its CAS fails against zero or a new owner,
and it retries. If setting succeeds before unlock, the owner's exchange reads the
bit and calls wake-all. A park racing after that exchange either fails the atomic
compare-and-park check (EAGAIN), or observes a later identical owned-and-marked
state; that later owner will also wake-all when it unlocks.

After an unlock, a fresh owner may acquire without the bit: all waiters that were
actually asleep when the old wake-all took effect have been made runnable.
Awakened contenders must retry acquisition or mark the current owner before
parking again. Late old contenders cannot newly sleep on an unmarked state,
because their expected value includes the waiter bit. This also handles a barging
new owner between the old exchange and wake-all: old sleepers are still woken by
the pending wake-all, even if the new owner has already unlocked without a wake.
No new waiter can rely on a wake from an unmarked owner.

This argument assumes the existing backend provides atomic compare-and-park,
correct atomic modification ordering and genuine wake-all of already queued
waiters; it does not establish fairness or bounded starvation. It must not be
combined with replacing wake-all by wake-one: sleeping waiters could then remain
after a new owner clears the bit. The patch does not introduce that change.
Acquire CAS and release exchange continue to synchronize protected payloads.

## Source-derived host verification

Run `sh run-spark.sh` on Spark1, never locally. It compiles one host executable
with accepted Clang 19.1.1; no project build, browser build or QEMU. Both variants
are extracted from the pinned actual source (four complete functions from
`thread_mutex_timedlock` through `thread_mutex_unlock`), not rewritten lock
algorithms. The host shim supplies Linux real threads, real private futex
compare-and-park/wake-all, cached native TIDs, timeout conversion and counters.
Host mutex layout uses the exact relevant fields/constants; host pthread ABI
conversion helpers and target ABI padding are omitted. This is not an ARM guest
ABI/integration test. The timeout helper is a host shim, so conversion behavior
of target mlibc itself is not independently tested here.

Checks cover normal/recursive/errorcheck lock and trylock, recursion counts,
nonowner errors, invalid nanoseconds, past/future timeout, successful realtime
timed acquisition, injected EAGAIN/EINTR retry, deterministic unlock-before-park,
six concurrent contenders with protected counter checks, additional yield before
parking, and producer/consumer visibility of ordinary non-atomic payload writes.
A 90-second watchdog catches hangs. The deterministic park race explicitly
asserts that a compare mismatch occurred. All checks passed for both variants.
The `check` counters in results.csv are cumulative across the two variants;
per-uncontended-case wake deltas are separately asserted to be 1000 baseline,
zero candidate (including recursive/errorcheck). Trylock never sets a fresh bit.

## Recorded bounded performance result

Spark1, same process and host, 12 samples per variant, 200,000 lock/unlock pairs
per sample, alternating order each round. Both variants use the same instrumented
backend. `environment.txt` records compiler, source and harness hashes. The host
was not exclusively reserved or CPU-pinned; this measures a Linux futex backend,
not the AluminOS backend. Counter overhead is included in both variants, and
baseline alone incurs the instrumented wake path.

Recorded median: baseline **145.43 ns/pair**, candidate **15.10 ns/pair**;
baseline makes 200,000 wake calls/sample, candidate zero. This demonstrates the
removed uncontended wake cost in this harness. It is not a browser performance
prediction. No Speedometer improvement is claimed. Final target validation must
verify the accepted closure actually includes this patched source, inspect final
symbols/instructions, exercise the real futex backend under contention, and
measure genuine paired Speedometer runs before any adoption claim.
