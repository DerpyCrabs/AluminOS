# Heap growth and system font source review — 2026-10-26

Verdict: **source approved for the proposed masked bootstrap integration**.
No implementation blocker found in the reviewed heap/growth adapter or trusted
embedded-font wrapper. This is not guest acceptance or whole-goal approval.
The parent must install the explicit 32 MiB growth call and policy registrations;
the new parent text guest path is not yet written/reviewed by this audit.

Scope: `kernel/src/heap.rs`, `heap_growth.rs`, `tests/heap`, ADR0045,
`ui/font`, `resources/fonts`, ADR0043, with narrow reads of the real FrameOwner
bridge, scene Frame/Image ownership, and proposed main call site. Read-only
source/evidence inspection and keyword/hash accounting only: no build, test,
VM, agent, source edit, or runtime verification. Only this audit is authored.

## Heap ownership, arithmetic and failure review

The existing 8 MiB bootstrap arena and early initialization remain. The closest
working allocator pattern (16-byte bitmap units, aligned first fit, matching-layout
deallocation) is extended to 64 additional descriptors without replacing live
storage. Each region requires nonnull page-aligned, nonzero page-multiple,
nonwrapping, isize-bounded storage. Publication rejects overlap with the entire
allocator static, including metadata, and other published regions. Capacity
addition is checked. Allocation never crosses a region boundary; alignment is
computed from the actual base address with checked arithmetic. Bitmap clearing
coalesces adjacent runs in either free order. Deallocation relies on the normal
GlobalAlloc live-pointer/original-layout contract, not hostile-pointer validation.
Default zeroed/realloc preserve those contracts, including original storage on
failed realloc. No client slice/reference is manufactured over allocator metadata.

`grow` borrows authentic static Frames from the permanently retained FrameOwner.
The existing private constructor validates normal WB RW/NX HHDM backing; real
`allocate` obtains a lease and initializes its bytes. Growth derives its pointer
from `Pages::as_bytes_mut`, ends the borrow, and retains the actual Pages token,
not merely its numeric range. A successfully published descriptor is permanent;
forgetting the preallocated one-element owner vector permanently retains the lease.
There is no callback, allocation, fallible operation or unwind point between
publication and forgetting that owner.

Owner-vector and full bitmap reservations occur outside the allocator lock and
use the already initialized global heap. Publication only validates and moves
prepared metadata. Rejected metadata drops after lock release; rejected growth
then releases the real Pages lease and owner vector. A lease failure drops the
reserved vector; bitmap failure releases the lease. Therefore preparation and
rejection do not recursively allocate/deallocate while holding the heap lock.
Successful growth adds permanent bookkeeping to `used_bytes`; recovery baselines
must be taken after growth. Host tests use the process allocator for bookkeeping
and do not demonstrate its production accounting or exercise authentic Frames.

The proposed call immediately after `resources.split()`, before Host construction,
is appropriate under the stated sole-CPU, IRQ-masked contract. Preserve the
explicit unsafe adapter and its masking justification at the call site. The
Acquire/Release lock does not confer IRQ/reentrant/SMP permission. The legacy
global-heap permission stream outside that execution contract remains separate;
this review neither resolves nor broadens it. Low-VA browser/libc/GC allocation
and mapping ownership remain parent work, distinct from HHDM heap capacity.

## Font bounds, image ownership and trust

The wrapper is no_std and forbids production unsafe. It checks 1 MiB trusted font
input, 4096 UTF-8 bytes/1024 scalars, 8..=48 px/em, width 1..=4096 and height <=128.
Finite bounded ascent/descent and glyph metrics are validated before raster work;
glyph sides <=128, bearings within +/-128 and nonnegative advance <=128 bound
pen/placement arithmetic. At most 1025 boundaries and a 2 MiB RGBA frame are
requested. Missing glyphs and controls fail explicitly. Logical caret/range
positions describe scalar UTF-8 boundaries and remain unclipped; the parent owns
display-string/preedit mapping and viewport clipping. No shaping, bidi, kerning,
grapheme, fallback-font or browser-font equivalence is claimed.

Glyph coverage modulates straight color alpha once, then RGB is premultiplied;
the integer source-over operation preserves RGB <= alpha, including overlapping
ink. Bearing/baseline conversion and clipping match the wrapper contract.
The wrapper trusts fontdue's metrics/raster consistency. Frame owns its bytes;
`freeze` consumes Frame, validates premultiplication and retains it in an Arc
without copying pixels or exposing later mutation. Its Arc allocation follows
normal OOM policy. Parser/hash-map/raster allocations likewise are not universally
fallible; the input-byte limit is not a hostile-font sandbox or a heap ceiling.

Dependency trust is explicit in this audit and the crate documentation/lockfile:
fontdue **0.9.5**, ttf-parser **0.25.1**, hashbrown **0.15.5**, allocator-api2
**0.2.21**, foldhash **0.1.5**, equivalent **1.0.3**, core_maths **0.1.1**, libm
**0.2.16**. The manifest disables fontdue defaults and enables only hashbrown;
recorded features show no fontdue std/SIMD/parallel parsing. This is not a claim
that all transitive code is unsafe-free or independently audited. Dependency
unsafe and allocation behavior are trusted, not hidden by our zero budget.
Parent workspace/lockfile and dependency-policy adoption must preserve that
feature selection; the standalone crate evidence does not establish a future
unified dependency graph.

Trusted asset snapshot: unmodified Debian fonts-dejavu-core 2.37-8 DejaVuSans.ttf,
759720 bytes, locally verified SHA-256
`ae7b7855e115a5966d8b1b3f80f254ccc117ec86f9965e202ee2940453837280`.
`DejaVuSans.LICENSE` retains Bitstream Vera copyright/trademark/permission notices
and the public-domain DejaVu changes. Preserve these notices when distributing
the embedded font. The separate Debian packaging GPL section is not the TTF
license. This approval is for this trusted asset, not downloadable fonts.

## Exact unsafe budgets for parent registration

Independently counted with `scripts/arch-check.py`'s comment/string masking helper,
without running its policy check or tests:

| Source | Exact count | Justification |
| --- | ---: | --- |
| `kernel/src/heap.rs` | 7 | Sync impl, init and publish entries, locked UnsafeCell access, GlobalAlloc impl and its alloc/dealloc entries. |
| `kernel/src/heap_growth.rs` | 2 | Trusted grow entry and publication call; authentic owner retained. |
| `tests/heap/tests.rs` | 13 | Test-only init/allocator operations, real host backing allocation, four growth blocks, unwind guard deallocation. |
| `tests/heap/freestanding.rs` | 0 | Historical module fixture, not link proof. |
| `ui/font/src/lib.rs` | 0 | Production unsafe forbidden. |
| `ui/font/tests/raster.rs` | 0 | Safe API tests. |
| `ui/font/examples/preview.rs` | 0 | Safe preview example. |
| `ui/font/examples/allocation.rs` | 5 | Host-only GlobalAlloc impl, two unsafe methods, two System forwarding blocks. Layouts/pointers forwarded unchanged; atomic counters neither allocate nor dereference storage. Not linked into production. |

At inspection, policy still records heap=6/tests=7 and lacks growth/font entries.
Parent must register the above exact counts and required layer/dependency entries;
this audit does not claim the current policy gate passes. Any parent call-site
unsafe increment belongs to its separate integration review/count.

## Capacity and evidence limits

The planned 32 MiB addition yields **40 MiB (41,943,040 bytes)** total published
storage. Its bitmap is **262,144 bytes**, plus permanent owner-vector storage and
allocator rounding, paid from existing heap space. Each growth call requires one
contiguous physical lease; allocation cannot span regions. No automatic OOM
growth is introduced. Source approval assumes successful explicit growth before
font parse; an 8 MiB-only configuration remains blocked for this font.

Retained author evidence reports 10 focused heap tests on Spark2 and 3 font tests
on Spark3. The heap source/test hashes match the evidence manifest exactly:
heap `ba4d1e5f33997003089c855c2c08cedc5835d5b925cfe2dd8f66887ae52290f6`,
growth `d4bab76e9f0a3f089a1f02a1a88aa7a03a92c5bad44fad1f4526e9aece1a0f92`,
tests `bb469a7cae45df80196be35239d3a7c23c1e46c8ec2e1c48798f52868eac7c4c`.
Font production source reviewed here hashes to
`348c0f1cd839c3054dc75a61ff521fe989cb5f6add51870de39efff94372eb19`.

Heap evidence includes actual x86 kernel linkage with real Frames/Pages and the
isolated proposed 32 MiB hook (10.15 s), not merely an rlib. Font evidence proves
the separate no_std x86 library build and records soft-float helper definitions;
it is not a final combined kernel/font link. No checks were rerun here.

The allocation log records **19,011,464 live requested bytes** after font parse,
**19,041,872 parse peak**, and **20,003,431 peak** across ten sequential maximum
sample line draws, with line/font drop recovery. These are aggregate requested
bytes, not a single-allocation requirement or universal peak bound. Heap tests
also exercise individual allocations of 19,011,464 bytes, a useful conservative
contiguous-allocation check. Measurements exclude allocator overhead, stacks and
embedded rodata; simultaneous retained parent images/other consumers are separate.

The accepted earlier thread guest run used the OLD heap and proves nothing about
new growth. First growth/font guest use, the new text guest path, combined linkage,
and runtime mapping/execution acceptance remain explicitly unreviewed here.
