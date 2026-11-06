# Native C/C++ toolchain

Use [the current Ladybird recipe](current/README.md) for source pins, dependency
licenses, SDK preparation, engine builds and measured runtime coverage. The
production entry uses that engine; earlier compile-only milestones are retired.
Builds and executable tests run on Mind/Spark, with deployment through
`scripts/remote.sh` as described in [AGENTS.md](../../AGENTS.md).

The current SDK reuses generic native libc/compiler inputs from the isolated
Spark workspace. These inputs are not an alternate Ladybird engine. Keep their
source locks, license notices and reproducible build inputs; do not bootstrap
over an edited workspace. The current recipe specifies the exact package
manifest and hash consumed by a browser build.

The libc personality's ABI is documented in
[RUNTIME-ABI.md](../../personality/libc/RUNTIME-ABI.md). The capacity-aware frg
reactivation fix and allocator bridge are applied when freezing native inputs;
regression cases and generated manifests remain under ignored runner output.

Original bootstrap/compile logs remain under retained evidence directories and
in Git history. They establish only their recorded historical scope. Current
runtime acceptance comes from the matching image's final remote report and
host validators, not an archive link or an old compile milestone.
