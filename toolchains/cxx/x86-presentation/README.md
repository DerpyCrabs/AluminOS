# x86 presentation ordering and shadow style derivative

This opt-in recipe preserves the accepted x86 snapshot ABI and existing
`>1` queued-presentation threshold. It does not enable ARM native surface leases.
The actual x86 compositor loop can receive backing replacement commands while
waiting, then paint its superseded back store before consuming those commands.
It now uses the exact shared command handoff guard, preserving a newer viewport.

The Document source is the authenticated **interaction derivative**, not the
stock SDK file. It retains native focus notifications. Its style traversal is
byte-identical to the ARM preimage; the same three shared replacements fix
inherited/custom/rebuild propagation through shadow roots. No other Document
function changes.

`test_production.py` executes the complete extracted x86 compositor loop with
controlled primitives. Original fails superseded-backing paint; fixed passes
four replacement/viewport interleavings and the unchanged allowance of one
queued callback. Wrong-threshold and lost-viewport controls fail. The Document
matrix executes the real style function for original/guard-only/fixed variants
and inherited/custom/rebuild/no-op reasons. This is not a full threaded browser
test; actual current UI replay remains a separate gate.

Preparation authenticates the accepted parent descriptor, every parent input,
the two original archive members, compiler, database and actual predecessor
command. It records the complete header dependency closure and reproduces each
original object byte-for-byte before compiling the fix. Only source/output
arguments change. SDK sources, headers and parent archives stay unchanged.

The packager changes only `RenderingThread.cpp.o` and `Document.cpp.o` in
`liblagom-web.a`. It preserves member names/order and every other payload, archive,
bridge and resource. It retains the original Web archive, parent descriptor and
evidence, compiled sources/objects/logs/commands/dependencies, and full replacement
manifest. The draft is immutable, explicitly unaccepted and has no default
selection effect. Publish only after parent review.

On mind, with authenticated original sources copied under the given directory:

```sh
ALUMINOS_X86_PRESENTATION_ORIGINALS=target/x86-presentation-originals03 \
  python3 -B toolchains/cxx/x86-presentation/test_production.py
python3 -B toolchains/cxx/x86-presentation/test_package.py
```

Production objects are **cross-compiled only** on Spark2 using its preserved
`/home/crab/Projects/AluminOS-cxx-entry` SDK, after coordinating compiler slots:

```sh
python3 -B toolchains/cxx/x86-presentation/prepare.py SDK renderer \
  artifacts/x86-presentation/RENDERER --parent ACCEPTED-X86-CANDIDATE
python3 -B toolchains/cxx/x86-presentation/prepare.py SDK document \
  artifacts/x86-presentation/DOCUMENT --parent ACCEPTED-X86-CANDIDATE
python3 -B toolchains/cxx/x86-presentation/package.py build SDK \
  ACCEPTED-X86-CANDIDATE RENDERER DOCUMENT NEW-DRAFT presentationhandoff-x86-01
```

The accepted parent descriptor is `825f8ca0…`; compiler `4060e277…`, x86 database
`618b8a2f…`, archive tool `facf5c7b…`, actual Document command `dcf36d6c…`.
Full pins are in `prepare.py`. Spark2 raw preparation stays under
`AluminOS-platform-cross-20261031-d4420fc8/artifacts/x86-presentation/`:
renderer02 reproduces member `30276b27…` and records 928 dependencies;
document03 reproduces focus-enabled member `6c26e7a5…` and records 1283.
Stock Document01 and rejected Document02 remain preserved and are excluded.
Mind old/fixed/mutation artifacts and setup failures remain under the platform
tree's `target/x86-presentation/` and `artifacts/platform/`.

No x86 executable test or guest runs on a Spark or the local coordinator.
No theme, workspace stability, media or performance acceptance follows from
object preparation or packaging alone.
