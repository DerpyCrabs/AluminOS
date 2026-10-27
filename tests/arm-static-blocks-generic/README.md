# Generic opt-in static2MiB leaf support

`kernel/memory/src/tables.rs` adds the agreed backend defaults:
bootstrap_block_pages, encode_block, leaf_pages and validate_span. Existing
encoders remain4KiB-only unless they explicitly opt in. Only512-page level2
blocks and single-page level3 leaves are admitted. The default span validator
retains per4KiB canonical-location roundtrips and physical-address checks.
The conservative finite P*512 budget remains measured in4KiB-equivalent pages,
even though block compression could encode more memory.

Bootstrap preflight and construction share the exact greedy selection helper.
A block requires Normal+ReadWrite, aligned2MiB VA and PA, at least512 remaining
pages wholly within ONE intention. Prefixes/tails stay4KiB. Even adjacent uniform
intentions are never combined. Existing entry alias validation is unchanged.
ARM descriptor encoding/opt-in is separately owned in arch/aarch64/paging.rs;
the parent selects it only for the Google final bootstrap encoder.

Fresh inspection independently decodes every reachable descriptor. A block must
have valid level/size/alignment, complete canonical/PA-span validation, and exact
translation/effective attributes throughout one containing intention. Holes or
cross-intention blocks fail. leaf_pages counts512 for each block, while the new
block_leaves counts actual freshly decoded2MiB descriptors. Neither count is
inferred from construction policy/bookkeeping. The original4KiB leaf path keeps
its physical validation and single-origin geometry/permission checks; it does
not repeat whole-span/end-location checks per4KiB leaf.

Live extension/change still emit4KiB leaves and reject blocks encountered on a
mutation path. No promotion/demotion, ownership change, skipped inspection,
persistent hardware-authority cache, or new unsafe code was added. The prior
exact-manifest clone optimization remains intact. All prospective/old/actual
readbacks and actual-root checks remain.

## Focused remote evidence

Spark1 only, nightly-2026-10-26, at most8 compiler jobs TOTAL. The ARM sibling and
this task used the compiler slot sequentially. The focused generic command:

```
CARGO_BUILD_JOBS=8 cargo test --offline --manifest-path kernel/memory/Cargo.toml --lib --test static_blocks --test tables --test extensions --test removal
```

passes32 tests:3library,5both-encoder/adversarial extensions,2real-store removal,
6new static-block regressions and16generic table tests. Coverage includes:

* Actual ARM block/default descriptor and page-count differences; exact preflight.
* Aligned spans,4KiB prefix/tail, mismatched PA alignment and readonly fallback.
* No block crossing intentions, holes or permission boundaries, including an
  independent reachable-prefix inspection that excludes orphanL3 bookkeeping
  and specifically requires whole-span Mismatch.
* Fresh wrong PA/AP/AF/reserved-bit/misaligned descriptor rejection and restoration.
* No-op publication and corruption of an old block rejected before publication.
* Dynamic4KiB extension/protection/unmap beside blocks, with unchanged block count;
  attempted block mutation rejected without promotion/demotion.
* Default span validation catches invalid INTERIOR4KiB geometry/physical pages
  before any write, not merely endpoints.
* Existing default/x86 encoder, alias, capacity, descriptor, root and readback tests.

After final formatting and strengthening the boundary fixture, only the6new
static-block tests were repeated; all pass. Production source did not change
between the parent's build-only audit and this final test. Separate ARM-format
6-test evidence is owned by the sibling; this directory does not duplicate it.

The registered full architecture harness was also attempted with a6-test filter.
Its first attempt lacked a host C compiler environment; after configuring the
existing pinned Clang, compilation exposed unrelated pre-existing harness
frame_owner/time-module wiring. Both diagnostics are retained, and no full
architecture-suite success or broad harness repair is claimed. Parent later
made timing types conditional to remove the default-only time dependency; the
historical frame_owner fixture issue remains outside this task.

Parent owns the integrated ARM build/stack audit and genuine guest block-count,
latency and benchmark observations. Host semantics tests are not hardware
activation or a measured guest speedup. No guest was run by this task.
