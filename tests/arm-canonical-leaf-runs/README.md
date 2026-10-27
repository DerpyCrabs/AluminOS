# Fresh canonical contiguous4KiB leaf runs

The optional TableEncoder capability defaults false. ARM enables it only with
`Format::with_canonical_leaf_runs()`; the parent enables that flag only in the final
Google/Speedometer ARM kernel profile. The capability supplies an exact canonical first descriptor for
a uniform Normal VA/PA span under the CURRENT freshly decoded ancestor context,
with fixed4096-byte raw stride. Unsupported kinds returnNone.

FreshWalker attempts runs only atL3, wholly inside ONE validated intention and
the remaining slots of ONE L3 table. Runs contain at least2 pages. It derives
expected PA/attributes from that intention, not observed descriptor contents.
The first actual word is read once by the ordinary walker; every remaining word
is independently read through TableStore in the same inspection and exactly
compared against a checked first+i*4096 sequence. No word is skipped or inferred
from another word, no hash/snapshot is accepted, and no hardware authority is
cached across operations. The new canonical_leaf_runs report counts only runs
whose complete actual sequence passed; leaf_pages retains4KiB coverage counts.

ARM validates the complete VA/PA interval using the same supported contiguous
48-bit geometry proof already used by its explicit static-block profile. It
constructs the canonical first leaf and decodes that expected word once under
the current ancestor context, checking exact effective read/write/execute and
kernel-only access. Validated first/last PA bases, checked stride addition, and
unchanged non-PA bits at the final descriptor prove the PA field cannot carry
into any attribute bit at an intermediate word. Every actual word must match.
Normal RO/RW/RX are supported; Device/framebuffer and single-page spans retain
the decoder path. Default/x86 capabilityfalse paths add no per-leaf span or
endpoint geometry work; the false gate can be eliminated by monomorphization.

Canonical verification is deliberately stricter than general effective-access
decoding: a nonemitted alternate encoding can be rejected even if an ancestor
would make its effective permissions equivalent. It never accepts additional
permissions. Existing checks/publication/readbacks, dynamic4KiB mutation and
static2MiB verification remain. No unsafe code, cross-operation cache, hash or
inspection removal was introduced.

## Focused remote tests

Spark1, pinned nightly-2026-10-26, maximum8 compiler jobs; parent/sibling builds
were coordinated to avoid overlap:

```
CARGO_BUILD_JOBS=8 cargo test --offline --manifest-path kernel/memory/Cargo.toml --test canonical_runs --test tables --test extensions --test removal --test static_blocks --lib
```

All38 checks pass (6new canonical-run tests plus32 relevant existing checks).
After formatting changed code and strengthening the adjacent uniform VA/PA
boundary fixture, only the6new tests were repeated; final checks pass. Their coverage includes:

* Explicit opt-in/defaultfalse, separate static-block flag, and exact-once fresh
  read coverage of EVERY slot in EVERY reachable allocated table per inspection.
* First/middle/last PA and AP/user/AF/UXN/reserved/type-bit corruption; restoring
  a word permits a later fresh inspection, demonstrating no cross-run authority.
* Holes, intention boundaries, permission boundaries and L3 boundaries; an extra
  leaf in a hole is rejected, and separate intentions cannot merge into one run.
* Device/framebuffer/single-page fallback, ancestor readonly/PXN restrictions,
  and deliberate rejection of a valid noncanonical encoding under ancestorPXN.
* A span reaching the last supported PA page without attribute carry, and a span
  crossing that physical-width limit rejected before any recipe is accepted.
* Changed old descriptors rejected before publication and no-op publication
  rejected by actual fresh readback. Existing both-encoder/default tests pass.

Logs and exact production/test source pins are in evidence/. These are host
numeric/descriptor tests, not hardware activation or a guest performance claim.
Parent owns flag adoption, actual run-count logging and integrated build/stack
review; no guest was run by this task.
