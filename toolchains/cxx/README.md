# Native C/C++ toolchain

Use [the current Ladybird recipe](current/README.md) for source pins, dependency
licenses, SDK preparation, engine builds and measured runtime coverage. The
production entry uses that engine; earlier compile-only milestones are retired.
Build and publish the complete system on Mind with:

```sh
scripts/remote.sh build --machine mind
```

The runner prepares the SDK, current engine and applications incrementally and
publishes on Mind. No component flags, manifest paths or manual transfers are
required. Desktop use is limited to editing, sync and Git.

The libc personality's ABI is documented in
[RUNTIME-ABI.md](../../personality/libc/RUNTIME-ABI.md). The capacity-aware frg
reactivation fix and allocator bridge are applied when freezing native inputs;
regression cases and generated manifests remain under ignored runner output.

Original bootstrap/compile logs remain under retained evidence directories and
in Git history. They establish only their recorded historical scope. Current
runtime acceptance comes from the matching image's final remote report and
host validators, not an archive link or an old compile milestone.
