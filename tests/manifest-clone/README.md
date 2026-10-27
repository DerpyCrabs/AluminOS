# Exact immutable manifest reuse

The bounded optimization changes only numeric manifest preparation in
`kernel/memory`. `Manifest` can now clone its private validated entries exactly;
its crate-private remove_exact removes one fully matching Mapping and compacts
survivors without changing their order, translation, attributes or permissions.
It exposes no entry mutation, subrange operation, frame lease or hardware access.

Extension planning clones the old manifest then applies the unchanged ordinary
insertion validation to the new request. Change planning clones, removes the
exact original intention, then applies the unchanged owned-alias replacement
validation. The old owner remains untouched on rejection. This removes the
quadratic prior/prior alias revalidation from reconstructing an immutable list.
No descriptor inspection, prospective check, actual readback, root check,
capacity bound, alias policy, ARM barrier/TLBI or x86 publication rule is removed.
No unsafe production code, kernel/capacity edit or hardware-validation cache.

Focused checks ran only on Spark1, pinned nightly-2026-10-26, max8 jobs:

```
CARGO_BUILD_JOBS=8 cargo test --offline --manifest-path kernel/memory/Cargo.toml --lib --test manifest --test extensions --test removal
```

All16 checks pass (3 library,6 manifest,5 extensions,2 removal). The two new
manifest regressions cover2048 full entries, exact order/capacity, independent
original ownership, rejection of new virtual/cache/WX aliases, preserved owned
RW/RO aliases, and rejection of partial/wrong-physical/wrong-permission removals.
The genuine production-store removal test also extends/removes an unrelated
mapping while the retained RW backing and RO owned view coexist. Existing
both-encoder extension tests still reject missing publication/readback, changed
identities/old descriptors, capacity violations and failed preflight writes.

After formatting the changed manifest/removal files, those affected targets
were repeated on the final retained sources:5 checks pass. No other passing
suite was repeated. Exact logs/toolchain/source pins are under `evidence/`.
This is a semantics-preserving algorithm improvement, not a measured guest
speedup. Six whole-tree inspections and other table/address scans remain;
parent owns integration, live phase timing and next guest measurement.
