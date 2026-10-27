# ARM derivative14: native render surfaces

Same pinned genuine Ladybird revision, LLVM19.1.1 flags and accepted inputs13
closure. Three genuine members change: NativeView.cpp.o in liblagom-webview.a,
and BackingStoreManager.cpp.o/RenderingThread.cpp.o in liblagom-web.a.
All other archive members, all74 other archives and allocator-bridge.o are
byte-identical to13; evidence/preservation.json verifies this by member hash.

ALUMINOS_NATIVE_SURFACES selects the explicit native surface lease ABI. The OS
owns both CPU raster stores. Persistent Gfx wrappers carry identity/lifetime;
the renderer obtains a fresh exclusive write pointer, wraps it temporarily,
executes the unchanged Skia display-list player, flushes and destroys temporary
views before finish. NativeView publishes the registered address as identity.
No pixel snapshot clone or import conversion occurs on this ARM path. Desktop
composition and display scanout remain unchanged algorithms.

One outstanding presentation orders the desktop reader's retirement before
store reuse. LibWeb tasks, microtasks, layout, GC, workload and timer policies
are unchanged. No claim of performance improvement follows from this build.
See ADR0097 and tests/native-architecture for ownership review and guest status.

recipe/prepare.py builds on Spark1 with the exact compiler SHA, preserved flags,
three source objects, maximum one compiler job, then clones inputs13 and replaces
only named members. verify.py checks archive/member preservation. Exact source,
commands, statuses, tool identities and manifest are in evidence/. Initial
archive assembly failed because copytree preserved a0555 input-directory mode;
finalize-initial.py records the corrected0755 assembly using the same compiled
objects. Both failed and successful command records remain distinct.

Spark1 artifacts: /home/crab/Projects/AluminOS-cxx-arm/refresh-14/inputs-14
Spark3 artifacts: /home/crab/Projects/AluminOS-cxx-arm-activation/inputs-14
The active freezer/lock authenticate this closure. The original inputs13 and
historical benchmark evidence are unchanged.
