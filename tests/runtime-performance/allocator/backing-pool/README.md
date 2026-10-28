# Native backing index checks

`model.c` includes the actual native-pages.c adapter. Only its dependencies and
owned-mapping service are supplied by a host model. This validates suballocation,
index retirement/reuse and content semantics, not guest ownership or speed.

Run `check.py <source-root> <fresh-output-directory>` on Spark2. It uses the
pinned Clang19 binary and the successful runtime02 native ABI command for a
separate native-object compilation, then runs the Linux service model. No
Ladybird, browser image or full benchmark is rebuilt. `result.json` records the
adapter/compiler hashes and outcome. Full objects stay on Spark2 at
`/home/crab/Projects/AluminOS-pool-index01/check01`.

Coverage: all4096 descriptors occupied plus direct fallback; mixed-order complete
retirement and recycling;9000 small extents spanning full pools; zeroed dirty
reuse and intact live neighbours;30000 mixed operations with alignments through
2MiB; mapping failure and exact final backing recovery. Native guest validation
of the index remains pending for the next integrated run.
