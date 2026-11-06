# Native browser integration

The current Ladybird port and its service ownership contracts are documented in
[the current port](../../toolchains/cxx/current/README.md). It replaces the old
archive-only browser milestone and its provisional engine revision.

Build the current engine package on Spark, then use `scripts/remote.sh` with an
authenticated `ALUMINOS_CURRENT_ENGINE` manifest. A2000 deployment on Mind consumes
the resulting frozen ESP through the separate VFIO contract. See
[repository instructions](../../AGENTS.md) for the exact launch boundaries.

The native [runtime ABI](RUNTIME-ABI.md) remains the OS/personality boundary.
Browser frontend, WebContent, compositor and media ownership are described in the
current port; the old single-owner archive handoff is not an implementation plan.
Historical native-browser archive audits remain in
[`toolchains/cxx/evidence/native-browser`](../../toolchains/cxx/evidence/native-browser/)
and Git history. They do not establish current engine startup or UI correctness.
