# Focused checks for native architecture

All compilation/tests ran on Sparks, pinned nightly-2026-10-26, maximum8jobs.
No local builds/tests or commits.

The gpt-6.1-sol implementation agent tested the unchanged SurfacePool/BGRA
source in Spark3 /tmp/aluminos-surface-native/ui/scene:1unit,7existing scene,
4new surface tests pass; ARM and x86 freestanding crate builds pass. Raw output
was returned in the agent's tool calls, not saved as a standalone log. Exact
remote tested source identities are retained in surface-tested.sha256; they
match local executable code. One later documentation-only line in lib.rs is
recorded in surface-post-test-doc.diff; no passing test was repeated for it. Tests cover retained-reader exclusion, same-allocation
reuse, stale identity, release with retained readers, failed-phase preservation,
invalid premultiplication and BGRA blending.

Native executor evidence is in services/executor/evidence/. Its focused owner,
mutation and compatibility checks passed on Spark3. Runtime implementation and
queue policy were moved without algorithm changes.

Parent launch-profile tests: two focused Google/Speedometer8GiB contract tests
passed on Spark3 run.60otGTLy. Source policy initially rejected a generated host
CMake compiler-ID file retained in earlier Linux failure evidence. The exact
file is now classified as host tooling. Source-policy and native contract
checks pass in run.1AYb0YED; raw successful and failed logs are retained here.

Parent full ARM browser image builds passed with genuine derivative14. The
x86 freeze initially rejected the parent's conditional NativeView source edit;
that edit is now confined to the ARM derivative and the pinned x86 source is
byte-identical again. A subsequent x86 full-image attempt stops at the existing
browser-entry/entry.cpp source-vs-artifact mismatch from earlier ARM work.
That pre-existing dirty source and all x86 artifacts are preserved. This tranche
therefore claims both-target executor/scene compilation, not a current complete
x86 browser image or guest acceptance.
