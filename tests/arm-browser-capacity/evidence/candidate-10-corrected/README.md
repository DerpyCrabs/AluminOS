# Corrected candidate10: build and source policy both pass

One fresh Spark3 browser-speedometer build-only `run.N0sxPeFI`, invocation
`run-1793103147016937517-777798`, passes max8 jobs. The same fresh immutable
snapshot's `scripts/arch-check.py --root <snapshot>` ran once and passes. Exact
ELF/source identities, build/policy logs and actual prologs/direct calls remain
here; the original candidate10 policy failure is unchanged in its separate dir.
No production edits, guest, server or broad tests by this task.

Parent changed common Layout::aligned architecture constructors and caller
selection, and reviewed/registered source-policy budgets. The ARM constructor
inlines (no standalone frame emitted). Full selected-frame comparison against
candidate10 is `frame-differences.json`: smoke drops752->704 bytes; a144-byte
backend diagnostic closure is renamed fromclosure1 toclosure2. All major and
aligned-path frames remain unchanged: main1503408, takeover1082624, setup3558496,
enter7344, change1328432, inspect133376, exported aligned ABI96, ledger752,
publish224, ordinary map_zeroed272, aligned reserve32/remove16.

Thus earlier conservative metadata/sort bounds remain valid. Bootstrap is now
main1503408 + smoke704 + runtime176 + change1328432 + inspection176448 =3009168,
leaving1185136 under4MiB. Browser metadata1506528 leaves590624 under2MiB remaining
guard; startup3565936 +metadata =5072464 leaves3316144 under8MiB owner. Workers
remain4MiB. No stale failed-policy result is represented as passing; this fresh
snapshot supplies the corrected pass. Constructor inlining adds no new frame.

These are finite changed-path bounds, not arbitrary recursion/panic guarantees.
Actual stack admission/guard/ownership checks remain necessary; parent owns the
actual aligned smoke and Speedometer guest verification.
