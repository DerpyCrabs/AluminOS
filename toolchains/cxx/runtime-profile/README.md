# Optional aggregate runtime profiling

Optional diagnostic integration is supplied by `instrument.py` and
`build-native-trial.py`. It creates a new source copy and trial bundle from the
exact normal01 descriptor, recompiles four source files plus entry/profiler,
and preserves unchanged archives. It never changes the accepted activation.
The native exporter samples cumulative counters at most once every five seconds
after the owner pump. Presentation remains uninstrumented, so its zero counter
does not mean zero presentation cost. The first build failed the pinned
missing-prototype warning; a shared export declaration corrects that in trial02.
Diagnostic guest run.4UqFY3m9 completes official Speedometer2.0 at24.29 versus
normal01's24.37, all480steps with the same30known errors. The~0.3% single-pair
difference is not a precise overhead estimate.80 complete aggregate samples have
zero clock errors/stack overflows. Last-sample exclusive totals are JS/native
callees151.98s, GC28.37s, raster23.86s, style7.98s, layout1.67s and recording0.50s.
These cumulative samples include startup/loading and precede final completion;
do not label their sum as benchmark CPU time. See `evidence/native-speedometer`
and `../arm-browser/derivative15/evidence/comparison.json`.
Use the same profile.cpp/header revision and category boundaries in native and
Linux diagnostic builds. Add a lexical `AluminosRuntimeProfile::Scope` at a
selected boundary. Scope lifetime must remain properly nested on its originating
thread/cooperative task. Do not transfer scopes between tasks. TLS must already
be installed; interrupt handlers must not enter the profiler.

The default backend uses CLOCK_MONOTONIC nanoseconds. This is wall elapsed time,
including descheduling, blocking, and cooperative pauses, not CPU time. Native
clock_gettime must implement that contract. An alternative backend is selected
with ALUMINOS_PROFILE_EXTERNAL_CLOCK and must provide monotonic_now_ns(uint64_t&)
without allocation, logging, exceptions, or profiler reentry. The profiler has
32 fixed TLS stack entries, fixed global lock-free 64-bit atomic counters, and
no dynamic storage, logging, reset, or allocation hooks.

Count and inclusive/max elapsed describe completed outermost intervals of each
category on each task. Immediately nested same-category scopes do nothing,
including no clock reads. JS -> layout -> JS reentry pushes a real frame: the
inner JS contributes exclusive time, but not another inclusive interval/count.
Thus a category's inclusive intervals do not overlap on one task. Different
categories' inclusive totals overlap and must not be added. Exclusive time
subtracts immediate measured children; it can be added across categories for
the covered intervals. It excludes unscoped work outside all scopes. Totals
across tasks may overlap in wall time and are not process elapsed time.

Overflow scopes are ignored and increment stack_overflows. Their work remains
charged to the deepest admitted parent. Clock failures/regressions increment
clock_errors and invalidate all currently active intervals; already committed
children remain counted. Subsequent intervals recover normally. Diagnostics
therefore imply incomplete data, not a usable exhaustive time decomposition.
Counters wrap modulo 2^64; snapshot does not attempt to repair overflow.

snapshot() is allocation-free and nonblocking. Atomic fields are individually
race-free but not a coherent transaction; call after all profiled work is
quiescent for final results. Active scopes are absent from its totals. There is
no runtime reset: retain before/after snapshots or start a new process. Maximum
is lifetime maximum and cannot be derived for a subinterval by subtraction.

Suggested integration boundaries inspected in strict06 Ladybird source:

- JS: Bytecode::Interpreter::run_bytecode in Libraries/LibJS/Bytecode/Interpreter.cpp.
  It includes synchronous native calls; exclusive accounting separates marked
  style/layout/GC work. Parse/compile and native-only JS operations outside this
  entry are not covered. Avoid per-instruction/function instrumentation.
- GC: actual collection in LibGC/Heap.cpp after deferred-collection returns,
  through sweeping. Keep post-GC tasks outside or label their inclusion explicitly.
- Style: Document::update_style after no-work/template returns. Parent-document
  layout happens before these checks and should retain its own layout scope.
- Layout: Document::update_layout after update_style and no-work returns, near
  the existing ElapsedTimer start. Includes tree build/post-layout bookkeeping.
- PaintRecord: Document::record_display_list after the cached-list return.
- Raster: DisplayListPlayer::execute around locking/replay/unlocking, not each
  execute_impl command; nested display lists must not multiply inclusive time.
- Presentation: agreed producer submission boundary in each frontend. This does
  not measure physical scanout or compositor completion. Keep those separately
  labelled if measured.

Existing UPDATE_LAYOUT_DEBUG and GC print_report paths print diagnostic detail;
do not use them as score instrumentation. strict06 Heap.cpp also contains
AluminosRetention12 per-GC/deferred logging; inventory/disable or report that
separately before calling a score uninstrumented.

Keep diagnostic results and artifact identities separate from uninstrumented
scores. Measure profiler overhead on representative workloads (especially nested
bytecode scopes, atomics and clock calls) before using its proportions to guide
optimization. Immediate duplicates still incur constructor/destructor checks;
non-immediate reentry requires timestamp reads. Do not time malloc on every
call: general allocation needs a separately scoped count/size-bucket design
with explicit allocator coverage, including realloc/aligned allocators and
external/custom pools. GC-cell byte counts do not cover general C++ allocation.

Deterministic scaffold (run only when compiler slots are available):

```sh
clang++ -std=c++20 -O2 -Wall -Wextra -Werror \
  -DALUMINOS_PROFILE_EXTERNAL_CLOCK profile.cpp test.cpp -o runtime-profile-test
./runtime-profile-test
```

It checks nesting, suppressed duplicate clock reads, JS reentry, failure and
regression recovery, and stack overflow. It is not a timing-overhead benchmark
or native/Linux integration acceptance test.
