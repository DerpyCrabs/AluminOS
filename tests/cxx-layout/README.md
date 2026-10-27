# x86 C++ image layout regression

Run on Spark only (no guest execution):

```
python3 tests/cxx-layout/check.py arch/x86_64/linker.ld
```

`CXX_LAYOUT_LD` can select the pinned `rust-lld -flavor gnu` instead of
`ld.lld`. This links x86 fixture objects and invokes the production image
layout checker, checks lifecycle priority order and TLS bounds, and rejects
malformed section metadata. Empty lifecycle/TLS and TBSS-only variants also
pass the production checker.

Evidence was produced on Spark2 in
`/home/crab/Projects/AluminOS-runs/cxx-layout.T83xgYFj`.
`red.log` is the original writable-rodata failure after adding the production
checker to the fixture. `green-lld18.log` and `green-lld23.log` cover the final
expanded fixture. `actual-layout.log` and `actual-readelf.txt` cover the genuine
Cxx kernel built from the previous failed invocation's frozen source and
unchanged native archives, with only the three changes in `source-delta.json`.
`provenance.txt` records the build command; `build.log` includes existing compiler
warnings. Source is frozen in the remote `source/`, with full hashes in the
remote `source-manifest.json` (SHA-256
`17a0dada029c2743b1088fb57469757e30d5620749a73dde279f634b2012f2fa`).

No guest execution is claimed. ADR0061 records the immutable lifecycle contract.
