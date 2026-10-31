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
Guest root-origin classification remains pending.
