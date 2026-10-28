# Pinned source instrumentation

`instrument.py` is a source-only scaffold. It has not been executed, compiled,
or runtime-tested. It creates a new full source-tree copy; the destination must
not exist and must be disjoint from the original. It validates all four original
file SHA-256 values and replacement anchors before copying. It preserves symlinks
without traversing them and rejects symlinks anywhere in an instrumented file's
relative path. A successful run writes
`aluminos-runtime-profile-transform.json` with original and transformed file
hashes, paths, selected header include, and categories. On filesystem failure a
partial destination may remain; a missing manifest means it is not a completed
transform. There is no in-place or hash-bypass mode.

The source pins were inspected over SSH on spark-2 under
`/home/crab/Projects/AluminOS-closure15-normal01/work/native-source/ladybird`.
They identify the accepted reconstructed sources, not an upstream checkout.
The file hashes embedded in the script are the input acceptance gate. They are
not a hash of the whole tree. Parent integration must retain the accepted tree's
provenance and pin all other inputs separately.

Invocation, after choosing the diagnostic include layout:

```sh
python3 toolchains/cxx/runtime-profile/instrument.py \
  --source /path/to/accepted/ladybird \
  --destination /path/to/new/diagnostic-ladybird \
  --profile-header AluminosRuntimeProfile/profile.h
```

The header argument is mandatory and is an include path, not a copied file.
Build integration must provide that header and compile/link the matching
`profile.cpp` once. The script neither activates a build nor changes compiler
options. Both native and Linux diagnostic variants must use the same transformed
sources, profile revision, and category meanings. Keep uninstrumented artifacts
and results separate.

## Exact measured intervals

- JS: the entire `Bytecode::Interpreter::run_bytecode` lexical body, including
  stack-limit check, synchronous native calls and exception exit. It excludes
  parsing/compilation and native JS work outside this entry. No instruction loop
  or individual function instrumentation is added.
- GC: after the collection-type-qualified deferral return and before creation of
  the root containers; includes gathering/marking for normal collections,
  root-container destruction, finalization, weak sweeping and dead-cell sweeping.
  Includes the existing logging performed inside those operations. Excludes
  timer setup, `retention_roots = 0`, deferral logging/return, `dump_allocators`,
  restoration of `m_collecting_garbage`, and `run_post_gc_tasks`. For a non-normal
  collection, finalization and sweeping are still measured. To make one lexical
  scope span both collection modes without timing deferrals, the transformation
  lifts only `collection_type == CollectGarbage && m_gc_deferrals` into an early
  guard inside the existing TemporaryChange block. Timer/reset order and all
  original log statements and operations are preserved.
- Style: `Document::update_style` from immediately after the template-content
  return through function exit. Excludes parent-document layout, browsing-context
  return, animated style update, transition generation, `:has` invalidation and
  pending style invalidation before this point. Those exclusions are intentional
  and mean this is style computation, not exhaustive style-related work.
- Layout: `Document::update_layout` after navigable/no-work/template returns and
  the call to `update_style`, before text-block cache invalidation, through exit.
  Includes display-list invalidation, viewport lookup, tree building, layout and
  subsequent bookkeeping. Existing elapsed timer/debug logging stays intact.
- PaintRecord: `Document::record_display_list` after the cached-display-list
  return, before new list allocation, through exit. Includes record-related
  property preparation and cache update; cache hits are uncounted.
- Raster: `DisplayListPlayer::execute` in `Painting/DisplayList.cpp` from entry
  through exit, including scroll-state setup/restoration and surface lock,
  replay, unlock. `execute_impl` is not instrumented. Recursive work performed
  through `execute_impl` remains inside the outer scope; immediate same-category
  `execute` nesting is suppressed by the profiler.

No presentation scope is added here. This scaffold makes no scanout/compositor
completion claim and does not add allocation instrumentation or optimizations.

## Native aggregate export boundary

Inspected accepted `work/entry/entry.cpp`, SHA-256
`c23e8ef0372f7e959297027845030090d47416f58e23359c58f14454f18aa633`.
`aluminos_browser_entry_v1_pump` asserts owner thread, validates view/count,
then performs at most 64 `dispatch_one` + `interaction_sync` pairs, testing quit
after each pair. A low-frequency diagnostic snapshot can be taken after the loop
and before its final return, at most once per five elapsed monotonic seconds.
If final quit-path output is required, snapshot after `interaction_sync` and
before the existing early quit return as well, using the same rate limiter or
an explicitly labelled final export. Do not insert export into every dispatch,
clock callback, scope destructor, or GC path. No entry change is supplied here.

At the post-loop boundary the synchronous scopes entered by completed dispatch
and interaction synchronization have returned. This is a convenient observation
point, not proof that every cooperative task or worker is quiescent. `snapshot()`
is nonblocking and allocation-free, but individually read atomics are not a
transaction and active scopes are absent. Existing retention logger output can
serialize aggregate lifetime counters outside measured scopes; logging cost
still perturbs subsequent execution and must be disclosed. Rate-limit using the
same proven monotonic clock contract, handle clock failure without a log storm,
and export `stack_overflows` and `clock_errors` with every sample. Do not reset
counters or treat the lifetime maximum as a sample-window maximum.

## Overhead and acceptance limits

Every admitted scope reads the clock at entry/exit and updates shared atomic
counters at completion. Same-category immediate nesting still adds TLS checks;
non-immediate category reentry reads clocks. Root gathering can observe profiler
stack data, so even allocation-free instrumentation can perturb conservative
retention. Fixed TLS must be installed before entering measured code. Scopes
must remain nested on their originating thread/cooperative task; interrupts must
not enter the profiler. Wall elapsed time includes scheduling/blocking, and
category inclusive totals overlap. Exclusive totals cover only marked work,
not the whole engine. Existing retention and debug logs remain and need separate
inventory in both diagnostic and uninstrumented comparisons.

Source pin/anchor checks do not establish C++ acceptance, clock correctness,
TLS readiness, actual runtime coverage, or low overhead. Those require the
parent's isolated compile/link and runtime validation when authorized. This
scaffold has no presentation or native export activation and no benchmark claim.
