# Presentation wait and backing-store replacement

The ARM workspace restore gate exposed `Surface(RetainedReaders)`: the shell
replaced its backing stores while a renderer waited for a queued paint callback.
That old callback still required acknowledgement, but its bitmap was superseded
and no longer published. The renderer then wrote its old back store before
consuming the replacement command; the desktop still retained that store.

The native renderer now returns to command consumption after a presentation wait
if commands arrived. It requeues the pending presentation, retaining a newer
viewport request when present. Existing acknowledgement counts, reader exclusion,
surface begin/finish and renderer shutdown remain intact. No pixel copies,
busy-wait retries or suppression of old callback acknowledgements are added.

`RenderingThread.cpp` is the pinned derivative14 source plus this native-only
guard. The archived derivative14 source and SDK stay unchanged. `test_handoff.py`
executes the complete production compositor loop with controlled wait/queue/lease
primitives: the original fails the retained-store write assertion; the fix paints
the replacement, both with and without a newer viewport request. This is a
deterministic interleaving regression, not a full threaded renderer test.

Remote reproduction:

```sh
python3 -B toolchains/cxx/arm-browser/presentation-handoff/test_handoff.py
python3 -B toolchains/cxx/arm-browser/presentation-handoff/test_package.py
python3 -B toolchains/cxx/arm-browser/presentation-handoff/compile.py \
  /owned/pinned-sdk artifacts/renderer-new
python3 -B toolchains/cxx/arm-browser/presentation-handoff/package.py \
  /owned/osrasterinterface01 artifacts/renderer-new artifacts/document-new \
  /owned/pinned-sdk /owned/trials/new-id new-id
```

The package authenticates both compiled objects and parent descriptor, replaces
only `RenderingThread.cpp.o` and the independently tested shadow-invalidation
`Document.cpp.o`, and verifies every other member, order and archive. It records
an explicitly incomplete audit and never changes the default browser selection.

Mind raw regression/setup failures and green results are retained under
`~/Projects/AluminOS-integration-20261031-parent01/target/integration-review/`.
The setup failures are separate from the original compositor assertion failure.
Spark2 object/package/freezer output is under
`~/Projects/AluminOS-presentation-handoff-20261031/artifacts/`.
The initial combined selection is
`presentationhandoff01@55c3eb4425b5b7a98f0ef921a54b381af95e6fe924480dbffdd8bab1346ea0e4`.
Compilation, controlled-loop regressions and freezer validation pass; live
workspace restore and readable-theme guest acceptance remain separate gates.
