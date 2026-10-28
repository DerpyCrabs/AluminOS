# Immutable image opacity and single-pass surface publication

OS compositor only; no Ladybird archive or benchmark changes. Frame validation
now derives whether all visible alpha bytes equal255, ignoring padding. Fully
opaque pixels necessarily satisfy premultiplication; all other pixels retain
the original rejection rules. The fact is private immutable Image metadata,
retained across cloning and failed recovery; successful recovery returns mutable
Frame storage and its next publication derives opacity anew.

SurfacePool::finish_write validates before removing its writable frame, preserving
correction after failure. The exclusive pool borrow then moves the validated
frame without pixel mutation into immutable storage, avoiding the old second
validation. The internal helper is private; callers cannot supply an opacity
assertion through the public API. No unsafe code or ownership bypass added.

Opaque images use row copies for RGBA, or a branch-free-per-pixel BGRA conversion.
Mixed-alpha images keep the original transparent/opaque/blended pixel behavior.
Scene clipping, ordering, destination clearing, padding and output format remain
unchanged. Existing independent scalar oracle covers formats, strides, clips,
extreme coordinates, transparency, layering and empty geometry. Added checks
cover padding, clones, failed recovery and recomputed opacity after mutation.

## Host evidence

Spark2 /home/crab/Projects/AluminOS-opaque-composition01, pinned
nightly-2026-10-26, four build jobs, native release benchmark CPU5. Initial
launch on Spark1 failed because Cargo was absent; retained as failed-launch-spark1.log.
No test/build ran locally. Source snapshots and hashes are retained.

candidate was opacity-only; candidate02 is the final single-validation version.
Final focused tests:15 pass, one explicit performance test ignored. Release
composition benchmark compares identical scenes against the independent original
oracle for correctness. For performance, compare the `candidate_ns` columns
across baseline-bench.log and candidate02-bench.log: the within-file `baseline_ns`
is the older scalar oracle, NOT the immediate pre-change implementation.
Seven samples of20 renders per cell; each executable alternates oracle/current
order, but baseline/candidate executable launches are sequential, not randomized.
Opaque-image median2.309ms→0.449ms; solid0.698ms→0.700ms, mixed-alpha7.182ms→7.288ms,
mixed-scene4.041ms→4.108ms. Small nonopaque regressions remain recorded.

publication.rs.txt (staged remotely as publication.rs) separately exercises ordinary SurfacePool begin/finish without
pixel mutation between cycles, sizes16x16/256x256/1280x720, alpha255/127,
BGRA padded rows, seven samples of100cycles. It checks final content. At1280x720,
opaque0.853ms→0.253ms, translucent0.856ms→0.481ms. Rendering is excluded from
that measurement. Commands: cargo +nightly-2026-10-26 test --offline
--manifest-path <baseline|candidate02>/Cargo.toml [--release], performance tests
run with taskset -c5 and -- --ignored --nocapture. Native guest acceptance and
application score are separate, not inferred from these host timings.
