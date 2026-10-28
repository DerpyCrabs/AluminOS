# Bounded small-object pointer cache — rejected host prototype

Spark1 /home/crab/Projects/AluminOS-small-cache-probe01, pinned Clang19.1.1,
-O2/armv8-a/no-outline-atomics, CPU5, serial builds. Baseline executable is
exactly the v2 binary from ../mimalloc-v3/. Commands and hashes identify both.
Same16 working-set cells and three samples per executable/cell; all32 processes
pass content, unique allocation ownership and foreign-thread free checks.
JSON headers identify baseline/cache; CSV backend label is deliberately not
used to distinguish variants. medians.json records ns/pair.

The private prototype retains at most eight live allocations per small size bin
(up to1024bytes), in a thread-local pointer array. Cached objects remain allocated
to mimalloc until flush. Foreign-owner/aligned/full-page/overflow frees use the
upstream path. Every256 cache hits invokes upstream generic allocation to retain
bounded maintenance. No changes to Ladybird or production allocation symbols.

The extra cache overhead regresses most cells. It is NOT integrated or accepted.
Explicit final flush is tested; thread exit with a nonempty cache and explicit
heap destruction/default-heap replacement are not supported by this prototype.
Do not expose it as general malloc without resolving those lifecycle contracts.
Realloc/calloc/aligned allocation paths and native startup were not tested here.
The files are retained only to reproduce the rejected experiment. No browser
score or native performance claim follows from these host results.
