# CPU scene row/span composition evidence — 2026-10-28

This is an OS-owned CPU composition microbenchmark, not a browser or guest
benchmark. Actual guest profiling attributed about 1.94% of whole-window CPU
samples to `CpuRenderer.render`; the synthetic improvements below establish no
whole-window gain. No Ladybird source was changed by this work.

The candidate computes solid premultiplication once, visits clipped row slices,
and selects image byte order outside pixel loops using safe const-specialized
helpers. Opaque solid/image pixels replace destination bytes; transparent pixels
are skipped. Image alpha shortcuts rely on freeze validating premultiplied RGB.
All mixed-alpha arithmetic retains the original +127 /255 integer rounding.
There are no new allocations, image metadata/ownership changes, or unsafe code.

## Baseline and correctness

`baseline-renderer.rs` pins the pre-change renderer implementation copied from
`ui/scene/src/lib.rs` before edits. The same implementation is embedded verbatim
apart from type name and formatting in `ui/scene/tests/composition_oracle.inc` as
`OracleRenderer`, sharing original geometry/traversal types, so both renderers
operate on exactly the same Scene and Image allocations. The `.inc` file is
compiled as a private unit-test module, not as an independent integration crate.

640 deterministic differential scenes cover zero extents, negative positions,
nested parent clips, offscreen extreme positions, overdraw, all six boundary
alphas, solids, mixed-alpha and opaque images, both source formats, source and
destination padding, output format, and frame allocation reuse. A further 256
cases compare every solid alpha's exact rounded bytes. Existing ownership,
geometry, surface and format tests also passed. Final result: 14 tests passed,
1 benchmark ignored; both x86_64-unknown-none and aarch64-unknown-none library
builds passed. See `spark2-checks.log`.

## Measurement

Spark2 aarch64 Linux, isolated `/tmp/aluminos-scene-span-20261028`, pinned
nightly-2026-10-26, cargo offline, max one build job. No local builds or tests.
Each scenario has a 1280×720 frame, opaque background and 12 overlapping clipped
content nodes with retained images; image formats alternate RGBA/BGRA. Seven
rounds time 20 renders per implementation, alternating implementation order.
Exact full-frame equality is asserted before timing. Values are median ms/render:

| Scenario | Original | Candidate | Reduction |
| --- | ---: | ---: | ---: |
| solids | 5.107 | 0.700 | 86.3% |
| mixed_alpha_images | 9.139 | 7.175 | 21.5% |
| mixed_scene | 7.127 | 4.042 | 43.3% |
| opaque_images | 9.170 | 2.308 | 74.8% |

No measured regression occurred in these four fixtures; this is not evidence
for all workloads or other CPUs. The benchmark includes clearing/traversal, but
excludes fixture allocation, image generation and presentation. Mixed alpha is
deterministic generated data rather than a captured application frame. The
opaque-image fixture also includes the common opaque solid background.

Raw samples: `spark2-benchmark.log`. Toolchain, host and final checked source
hashes: `spark2-provenance.txt`; local corresponding hashes: `source-sha256.json`.
The recorded benchmark was run on the final hashed source after formatting and
the all-alpha test addition. Baseline and candidate were compiled in the same
test executable using identical toolchain/options.

Reproduce from an isolated copy of `ui/scene/` on Spark2:

```sh
cargo +nightly-2026-10-26 test --offline -j 1
cargo +nightly-2026-10-26 test --offline --release -j 1 release_composition_benchmark -- --ignored --nocapture
cargo +nightly-2026-10-26 build --offline --lib --target x86_64-unknown-none -j 1
cargo +nightly-2026-10-26 build --offline --lib --target aarch64-unknown-none -j 1
```
