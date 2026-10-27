# Genuine ARM fixed-purpose observation entry derivative07

Spark1 recipe `prepare.py` compiles exactly the snapshotted browser entry TU with
retained refresh03 flags and pinned genuine Ladybird headers/libraries. The
compiler uses `-fno-exceptions`; JavaScript throws return Completion errors.
`entry.o` is AArch64 and exports `aluminos_browser_entry_v1_observe`.
No other translation unit is compiled or replaced. Archive has one member,
`entry.o`. Original inputs06 is preserved and 75 other archives are byte-identical.

Spark1: `/home/crab/Projects/AluminOS-cxx-arm/inputs-07`.
Spark3: `/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-07`.
Archive: `libaluminos-browser-entry.a`, SHA256
`f5a59594860fc1f09f2d4a53c13822f600fedd7ef481e1296f15c1edf94aa15d`.
`deploy.py` reproduces the Spark3 copy from existing inputs06 plus the pinned
entry archive and prepared manifest. Both recipes retain originals and fail if
new output directories already exist. No activation defaults or locks changed.

The API is owner-only, nonrecursive, between dispatches. Caller authenticates
writable disjoint output and length pointers, capacity <=1MiB; bytes are copied
synchronously, no pointer retained. Statuses: 0 copied; 1 pending; 2 JS/engine or
invalid benchmark; 3 bad arguments; 4 export oversized/capacity insufficient with
required byte count. No trailing NUL. A zero capacity permits size querying.

Kind0 uses a fixed upstream ClassicScript evaluation path to read actual title,
location.href and document.readyState. Kind1 first reads native DOM summary state;
while absent/not valid it returns pending without running diagnostic JavaScript.
Invalid summary fails. After genuine valid summary/nonempty score, a fixed
read-only expression verifies numeric score syntax and nonempty upstream metrics,
then exports benchmarkClient.metrics, summary/result/title/URL/readiness and
observable query/viewport/DPR/step/suite data. Scientific notation is allowed
because upstream formats means with Number.toPrecision. No callbacks, benchmark
state, timers or results are replaced; no independent score is calculated.
Query configuration is retained from the real URL rather than inferred defaults.
The 1MiB cap bounds copied bytes, not intermediate JS serialization allocation.

Closest working pattern is genuine pinned Services/WebContent/PageClient.cpp
run_javascript; APIs/headers were verified against retained browser-base source.
The original compile attempt corrected AK Vector::contains to its predicate
signature. Packaging corrected immutable input file/directory modes on newly
copied destinations only. Failed attempts remain retained remotely; the final
compile/header/symbol/archive/preservation/source-pin evidence is here.

This is compile/source evidence. Native guest invocation, captured metrics,
screenshot verification, Google rendering/search and Speedometer completion are
parent acceptance work; none is claimed by this derivative.
