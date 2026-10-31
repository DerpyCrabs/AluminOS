# Native GC root diagnostic

This opt-in ARM derivative logs a non-null root outside the collector's actual
live-block set after each gathering stage. It never removes a root, changes
marking, changes pointer decoding, or recovers from the eventual fault. Stages
1–5 are embedder, conservative, explicit Root, RootVector and RootHashMap;
`kind` is the existing `HeapRoot::Type` ordinal. Logging uses the existing
allocation-free `retention-log.h` native route.

The exact prepared `Heap.cpp` source is pinned in `prepare.py`. Rebuilding it
with the actual compiler/database flags reproduces predecessor member
`9dca7629…` byte for byte. The diagnostic object changes only `Heap.cpp.o` in
`liblagom-gc.a`, atop the combined presentation/style candidate `55c3eb44…`.
All other members/order, archives, bridge and resources stay exact. No default
selection, bug-fix or stability claim follows from this diagnostic.

On Spark2, outside the preserved SDK:

```sh
ALUMINOS_GC_HEAP_SOURCE=SDK/native-source/ladybird/Libraries/LibGC/Heap.cpp \
  python3 -B toolchains/cxx/gc-root-diagnostic/test_roots.py
python3 -B toolchains/cxx/gc-root-diagnostic/prepare.py SDK PARENT NEW-OBJECT
python3 -B toolchains/cxx/gc-root-diagnostic/package.py PARENT NEW-OBJECT SDK \
  NEW-CANDIDATE gcrootdiagnostic01
```

The production gather-function fixture preserves null, valid and invalid roots
and checks stage/origin records; the original function fails the logging check.
The transformation roundtrip removes only diagnostic statements. Archive controls
reject reordered, missing or unrelated changes. Actual ARM compilation and all
three controls pass remotely.

Raw Spark2 output is under
`/home/crab/Projects/AluminOS-presentation-handoff-20261031/`:
`artifacts/gc-root01/`, `artifacts/gc-root-tests03.log`, and
`artifacts/gc-root-package01.log`. The first fixture compile failure and missing
freezer-script attempt remain in `gc-root-tests01.log` and `gc-root-freeze01.log`.
The explicit immutable bundle is
`target/gc-root-store01/gcrootdiagnostic01`, descriptor
`c7526e62d5e19de1920c9a044a937ad596624409afa88214089acf5bbfae4674`.
The exact-source UI replay first records the invalid root at stage 1 with kind
`VM`, before conservative gathering. Its raw results are in the UI worktree's
`artifacts/workspace/gc-root-replay01/analysis01/`; this identifies the source
category, not the corrupting operation.

## VM context diagnostic

`vm_context.py` prepares a second logging-only derivative. During embedder
gathering, a scoped live-block query lets the actual VM collector report an
invalid scalar or value-span root with its execution context, span/index and
encoded value. A final VM-root scan covers roots outside execution contexts.
The query is inactive outside the embedder callback. Neither diagnostic drops
roots or changes decoding, marking or execution-context layout.

```sh
python3 -B toolchains/cxx/gc-root-diagnostic/test_vm.py
python3 -B toolchains/cxx/gc-root-diagnostic/vm_context.py SDK PARENT OBJECTS
python3 -B toolchains/cxx/gc-root-diagnostic/package_vm.py PARENT OBJECTS SDK \
  NEW-CANDIDATE gcvmcontext01
```

Both original objects rebuild byte for byte before compilation of the changed
sources. Exactly `Heap.cpp.o` and `VM.cpp.o` change; archive order and every
other member/input remain exact. Actual production-function fixtures verify
retained roots, value-span provenance and scoped membership. Their original
collector fails the logging assertion.

Spark2 preparation, executable tests and packaging are retained in
`artifacts/gc-vm01/`, `artifacts/gc-vm-tests03.log`,
`artifacts/gc-vm-package01.log` and `target/gc-vm-freeze01/` under the parent
diagnostic tree above. Earlier fixture failures remain alongside them. The
opt-in store entry is `target/gc-root-store01/gcvmcontext01`, descriptor
`4cd845e0769d95f3798b209bf68fa7ad4f8f9cd7b2a6b550d766eac185f953d0`.
Its guest context classification remains pending; defaults stay unchanged.

## Initialize constants before publishing contexts

The prepared `ExecutionContext` constructor leaves constant slots untouched.
`prepare_for_ordinary_call` publishes the context before `internal_construct`
initializes instance elements; those operations can allocate before
`Interpreter::run_executable` installs constants. A pre-bytecode collection can
therefore scan stale stack bytes as values. The actual constructor, actual
NanBoxedValue tagging and actual VM collector reproduce this with poisoned
constant slots. Initializing constants to the existing empty value prevents
those false roots while retaining subsequently installed valid constants and
leaving argument initialization with the caller.

`context_initialization.py` changes only that constructor's initialization bound
and its comment, through an external header overlay. It rebuilds the four native
callers with nonzero constant counts: Interpreter, SourceTextModule,
AbstractOperations and the ExecutionContext allocation factory. The three other
macro callers have pinned literal zero counts and require no semantic change.
All four original objects match their exact archive occurrence byte for byte;
the changed compiler dependency files prove that the overlay was actually used.
SDK files, execution-context layout, root decoding and marking stay unchanged.

```sh
ALUMINOS_JS_SOURCE=SDK/native-source/ladybird/Libraries/LibJS \
  python3 -B toolchains/cxx/gc-root-diagnostic/test_context_initialization.py
python3 -B toolchains/cxx/gc-root-diagnostic/test_context_package.py
python3 -B toolchains/cxx/gc-root-diagnostic/context_initialization.py SDK \
  ROOT-DIAGNOSTIC-PARENT OBJECTS
python3 -B toolchains/cxx/gc-root-diagnostic/package_context.py \
  ROOT-DIAGNOSTIC-PARENT OBJECTS SDK NEW-CANDIDATE gccontextinitialized01
```

Packaging replaces exact member occurrences rather than every matching basename
(`AbstractOperations.cpp.o` occurs three times). Three executable archive controls
cover duplicate names, changed sizes/order, long names and unrelated changes.
Actual source execution covers zero/nonzero constants, arguments and valid roots.
Raw Spark2 results: `artifacts/gc-context-initialization02.log`,
`artifacts/gc-context-package-controls01.log`, `artifacts/gc-context-initialized01/`
and `artifacts/gc-context-package01.log`. The missing-path freezer attempt remains
in `gc-context-freeze01.log`; the correct standard freezer completed under
`target/gc-context-freeze02/`.

The explicit store entry is `target/gc-root-store01/gccontextinitialized01`,
descriptor `34751c30df684e7f4ed4b6b982adc5c53180195f2bf0407f1d42d7e488dbd0ae`.
It retains the first-stage Heap diagnostic, changes exactly four JS members,
and leaves every other input/member/order exact. This fixes the demonstrated
initialization exposure. The matched ARM replay below verifies bounded
regression behavior; broader stability, other targets and performance remain
separate gates. No default promotion follows.

## Matched ARM initialization replay

The predeclared pair in the parent Spark2 tree's `artifacts/gc-context-pair01/`
uses identical source13 manifest `af58910f…`, old shell assets4607, legacy idle,
one CPU/8GiB KVM, native inputs and the same finite/focus helper97f5363c. Both
owned boot copies preserve every resource/TLS/runtime byte; only their kernel
and copied clock differ. The control uses c752, the initialized case34751c30.

The control completes12 extra cycles, then reproduces the fatal during cycle13.
All five invalid-root records retain the same cell, first gathered as kind8/VM;
the fatal-state X1 matches it. Hardware exception registers were not captured in
this pair, and no fault instruction is inferred from LR.

The initialized case completes all20 cycles, all six palette/readability checks,
secondary retirement and fresh view4 reopening, with QEMU quit acknowledgment
and exit0. It has zero invalid-root/fatal/assertion records. Independent offline
replay verifies all160 clear/type phases against fresh native key completions,
selections, changed value pixels and retained body/overlay proofs. Tiled input
and the reopened view captures were inspected. This is one bounded matched pair,
not a claim of universal fault elimination.

Raw boots, serial, QMP, captures, timeout diagnostics and classifications remain
under that directory. `precollection-plan.json`, `replay_context_pair.py`,
`comparison-replay01.log` and `comparison-replay.json` retain inputs and the
reproducer. The interrupted delegated continuation and its automatic review
rejection remain separate from this directly executed physical UI replay; its
completed build artifacts were independently authenticated before use.

## Candidate without collector instrumentation

`package_runtime.py` combines the pinned presentation parent55c3 with the four
initialized JS caller occurrences from34751c30. It restores the entire original
collector archive and verifies every other runtime input against55c3. Only
`liblagom-js.a` differs from that parent; duplicate member names remain checked
by occurrence. Neither SDK compilation nor default selection changes.

```sh
python3 -B toolchains/cxx/gc-root-diagnostic/test_runtime_package.py
python3 -B toolchains/cxx/gc-root-diagnostic/package_runtime.py \
  PRESENTATION-PARENT INITIALIZED-PARENT NEW-CANDIDATE contextinitialized-runtime01
```

The explicit candidate is `contextinitialized-runtime01@cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411`
under the parent Spark2 tree's `target/gc-runtime-store01/`. Composition and
caller/inventory controls pass; logs remain in `artifacts/gc-runtime-package01.log`
and `artifacts/gc-runtime-package-tests02.log`. Standard trial freezing passes
under `target/gc-runtime-freeze01/`.

Its separate guest gate now passes 20 cycles, all six themes, secondary retirement
and fresh view4 reopening, with QEMU quit acknowledgment/exit0. Independent replay
checks all 160 physical clear/type phases against native completions, selections,
changed value pixels and retained body/overlay. The final tiled input and reopened
view were inspected. It uses source manifest `af58910f…`, identical old assets4607,
helper `97f5363c` and preserved TLS/resources/runtime from the matched pair; only
the kernel and copied clock change. No default promotion follows this bounded
uninstrumented qualification.

Reproducer, plan, boots, guest captures and replay live under the parent Spark2
tree's `artifacts/gc-runtime-replay01/`. The build invocation is
`source/target/xtask/logs/run-1793490054069079838-153067`; kernel SHA256 is
`4325156c0113353150132c3056f9fa4fadb3d3f46b9381fa9eb194119cadb0c4`.
`replay_runtime.py`, `replay01.log` and `replay-result.json` verify 456 stages and
result SHA256 `f3c231965a77e2ab06dd7f5bbb9ddda1fc1310827c4540dd9c3175eb1a6f1ae2`.
Two host-only setup failures remain alongside the successful run; neither
started a VM. This does not qualify x86, memory capacity or full media workflows.
