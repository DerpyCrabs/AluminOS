# Shell descendant retirement regression

`ShellView::close()` previously destroyed the top-level traversable directly.
The pinned implementation destroys top-level history documents, but their
`Document::destroy()` only removes child navigables from the registry. It does
not run each child document's task/timer cleanup. An associated child task can
then remain unrunnable while retaining its document/page/traversable.

The repair uses the existing public asynchronous descendant-destruction API
while the active document is fully active, then destroys the top-level in its
completion callback. Missing/inactive documents keep the previous direct path:
queuing cleanup on a not-destroyed inactive document would strand that task too.
Publication stop, native request cancellation/completion, weak retiring state,
collector, renderer join and FIFO/native stopped proof remain unchanged.

The executable fixture extracts the actual repaired close and original
Embedding collector/barrier bodies. Ten pinned engine method bodies drive
Document/Fetch/Task behavior; fixture allocation, GC eligibility, HTTP completion
and owner-queue boundaries are instrumented stand-ins, not an actual LibGC or
HTTPS execution claim. The original close is retained as a consumed negative
preimage. It exits42 with child not destroyed, one unrunnable task and timer,
after native finish, zero callback holds and a collection attempt. Actual repaired
source passes. Callback hold, disabled collection and barrier rejection/retry
have distinct controls; FIFO, foreign-page preservation, missing/inactive
fallback, async-before-stopped and wrong parent-first ordering are also checked.

Corrected03 authentication pins guest116/native099 and the copied raw serial,
QMP and failed close frame. All8673 frozen source files match;10 tested native
method bodies are unchanged by the recorded Document style derivative. Four
cancelled requests reach native finish6;446 completes later and a GC completion
record follows. Collected/barrier/native/shell close for15 are absent. This does
not identify Google's actual retained root or qualify a repaired guest close.

Mind reproduction from the owned `target/google-retirement01/test-source`:

```sh
python3 -B tests/shell-retirement/authenticate.py ../evidence
python3 -B tests/shell-retirement/test_lifecycle.py
```

Authentication03 and regression06 pass (5 tests/20 fixture executions), retained
in `/home/crab/Projects/AluminOS-platform-20261031-d4420fc8/target/google-retirement01/`.
Fixture binaries, source extracts, compiler commands and negative logs remain
under its `test-source/target/shell-retirement/`. Failed compiler/shim and
source-exclusion attempts are retained, not guest failures.

`compile_shell.py` performs a fresh focused ARM TU compile only, using the
frozen116 command `af9bb8d3...`, compiler4060 and frozen project headers. SDK
prefix/source/output relocation is explicit. All1091 SDK dependency bytes match
a read-only current collection from the SDK referenced by that command;624 also
match native099 source preparation. This is not historical frozen-header or
original-object byteidentity proof. Spark2 owned cross tree:
`target/google-retirement01/compile02/result.json` records1096 total dependencies,
ARM relocatable object `ae7872db...`, complete commands and hashes. The initial
preparation-only coverage rejection and staging failure remain alongside it.
No SDK/archive/image was modified, no candidate default was promoted, and no
guest/service was started.
