# Retained corrections

compile01 failed: adapter called nonexistent _mi_stricmp. Corrected to upstream
_mi_strnicmp with sizeof-literal bounds. Logs and commands retained separately.

compile02: mimalloc C object passed; C++ diagnostic compilation failed because
mimalloc.h's optional STL adapters include freestanding cstdint with conflicting
fast integer types and require unavailable std::shared_ptr. Private preparation
now guards that C++ convenience section off on __aluminos__, retaining the full
C API. Logs and commands retained separately.

compile03 passed. compile04 adds live-creator remote free. compile05 removes
unnecessary explicit lease-zeroing, reporting is_zero=false instead. compile06
adds actual Sysconf page/physical-memory queries and GetEntropy. Final compile06
passes both objects. Intermediate trees are retained remotely; final and failed
compile evidence is copied here. No native guest execution or success claim.

compile07 adds exported FAIL status/counter logging around the internal diagnostic
run, keeping existing BEGIN/PASS text. Both final objects pass compilation.

First native guest run run.xJlZDAFG/osmismoke01 failed status1, with maps/unmaps/
bytes/thread_cleanups all zero. That is a failed diagnostic, not allocator
acceptance; the earlier frozen objects remain unchanged remotely in compile07.

Compile09 adds observation only: raw allocation attempt count, requested size/
alignment/commit, last adapter error, native backend attempt/error, mem-init count,
and unsupported-operation count/bitmask. OPTIONS logs effective eager, delay,
arena, purge and disallow-OS settings. HEAP logs current/main heap/thread identity
and initialization state before allocation. These logs use the existing stack
retention logger and relaxed atomic diagnostics, without allocation or new locks.
Both objects pass compile-only on Spark2; no new guest run was performed here.
