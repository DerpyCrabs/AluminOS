# ADR 0017: Bounded additive table extensions

Status: accepted bounded integration on both architectures; see audits/2026-10-26-additive-acceptance.md.

## Bootstrap stack decision

The linked architecture builds place the deepest extension path below roughly
192 KiB, in addition to the current main frame (about 132 KiB on ARM and 186 KiB
on x86). The existing 256 KiB Limine stack is insufficient for that combined
path. Request 512 KiB explicitly before activation, retaining all bootloader
storage through the existing manifest contract. This bounds the combined path
below 384 KiB plus ordinary caller/formatting frames, leaving over 100 KiB
margin. Final linked prologues and guest execution still need verification.

The trade-off is 256 KiB more reserved bootstrap RAM, avoiding a restructuring
of already verified initialization ownership solely to compress its stack frame.
No page-size, lifetime or memory-protection rule is relaxed. This is not a default
stack size for future application threads; their stacks need separate accounting.
The architecture MAPPING documents' original 256 KiB caller restriction describes
the build before this parent integration change.

## Decision

Keep the production `TableEncoder`, `TableStore`, inactive builder and verifier.
Add a consuming `VerifiedTables::prepare_extension::<W>(Mapping)` returning
`PreparedExtension<S, E, P, N, W>`. Preparation has no storage writes. It reinspects
the old tree, copies and extends the manifest using its existing alias rules,
validates every requested VA and PA, computes exact topology and remaining arena
capacity, and checks unique physical identities for the entire prospective table
allocation. Identical virtual overlap is an error. Existing permissions, cache
attributes and translations cannot be changed. All leaves remain 4 KiB.

For ownership-preserving runtime callers, the additive entry
`try_prepare_extension::<W>(Mapping)` returns
`Result<PreparedExtension<S, E, P, N, W>, (TableError, Self)>`. Every preflight
failure returns the original `VerifiedTables` owner without storage writes, so
unsupported requests and capacity failures allow retry without dropping ownership.
Malformed external backing still requires fail-closed handling; returning an
owner is not re-certification of corrupted storage. The original consuming
`prepare_extension` entry remains a convenience API with its original error type.
Existing build/verify APIs are unchanged.

A bounded overlay records descriptor writes and simulates zeroed new pages. The
ordinary strict inspector verifies that entire prospective tree, including the
effective permissions inherited from existing ancestors. P bounds table metadata,
N bounds manifest entries and W bounds non-initialization descriptor writes.
An enormous request is rejected by the existing P*512 leaf limit before walking
its pages. The overlay costs O(W) per lookup; full inspection is bounded by
O(P*512*W + P squared + manifest comparisons). No allocation or generic unsafe
code is introduced. Callers must budget stack space for bounded arrays and their
copies; boot arena size does not imply an appropriate W for a kernel stack.

`new_pages()` exposes numeric table IDs and physical identities.
`initialization_writes()` and `publication_writes()` expose immutable
`ExtensionWrite { table, table_address, slot, expected, value }` records.
Only entries decoded invalid during preflight occur in the publication list.
New pages use the unused contiguous suffix of the same arena. No existing valid
entry is replaced, even when a request repeats its existing mapping.

`publish(callback)` consumes the plan, repeats old-tree, identity, destination
and prospective-tree checks, initializes new pages while unreachable, then calls
`FnOnce(&[ExtensionWrite]) -> Result<(), TableError>`. The callback performs the
actual publication writes through a separate trusted architecture boundary.
Generic code never lends out the store, encoder or a mutable live-table handle.
The updated manifest and report are committed only after callback success and
strict inspection of actual storage. A no-op callback fails readback. Dropping a
prepared plan is write-free. Existing build/verify callers need no changes.

## Authority and transition contract still required

These safe traits and callbacks describe numeric semantics, not physical access
capabilities. They can lie or share mutable backing. No result authorizes hardware
activation, proves race freedom, or supplies ARM/x86 publication barriers or TLB
maintenance. An architecture wrapper must own the complete permanent arena,
including unused slots, and serialize this transition with CPUs and other users.
It must establish stable physical identity and exclusive initialization rights,
account for hardware-updated descriptor bits, publish only the listed invalid
entries with appropriate atomicity, and order new-table visibility before parent
publication. Exact ARM and x86 cache/barrier/TLB sequences need separate review.
There can be several publication points; this is not an atomic multi-VA update.
The architecture must define what concurrent users may observe during transition.

Preflight capacity, alias, VA, identity and malformed-storage failures perform
zero writes. Once staging begins, a fallible/lying store or publication failure
can leave writes behind; there is no rollback claim. The consumed wrapper is not
returned on publication error. A real owner must retain permanent allocations and
fail closed or reconcile the transition under its trusted protocol. It must not
free active storage just because a generic wrapper was dropped. Before staging,
use `try_prepare_extension` to recover ownership on rejected preparation; runtime
owners must not use the dropping convenience entry.

The current 512-page boot arena is static/permanent and its verified store is
private. This API does not extract it or establish a runtime handoff. A future
architecture-owned transition must preserve every permanent RAM mapping and all
FrameOwner immutable coverage assurances throughout success and failure. No
removal, remapping, permission change, reclamation or Active mutation API is added.
Low-VA support here means the existing encoder's supported supervisor VAs; this
is not user-accessible application memory, an address-space switch or a process
isolation implementation. Physical frame/device allocation authority and safe
alias access remain outside the numeric manifest. In particular, the trusted
caller must consume/retain the corresponding `Pages` and forbid existing slice
access before lending a new RAM alias. MMIO admission must reject overlaps with
all RAM, even RAM with no virtual mapping in this manifest. These are explicit
architecture/owner obligations, not properties established by numeric acceptance.
The accepted frame-owner contract (10a2787) and unchanged Active mappings are
hard constraints on that future integration.

## Tests and evidence

`kernel/memory/tests/extensions.rs` imports both real architecture encoders using
the same paths as `encoders.rs`. Remote tests were authorized; the initial ADR
incorrectly described them as forbidden. All execution recorded below ran on
SSH alias `spark-3`, hostname `spark-acb5`, in the isolated directory
`/tmp/aluminos-extensions.UekYZRql`, on 2026-10-26. No local builds/tests, spark1,
agents, commits or QEMU were used. No runtime claims are made.

The source snapshot contains `kernel/memory` source and Cargo manifest, the
focused extensions test, both production `arch/{aarch64,x86_64}/paging.rs` files
at their actual relative paths, and the pinned `rust-toolchain.toml`. A minimal
remote workspace has only `kernel/memory` as a member, resolver 3. RED and GREEN
have independent directories and build output. RED substitutes only `tables.rs`
from committed `10a2787`; GREEN uses the current implementation. The same tests
were copied to both before execution. Remote rustfmt used `skip_children=true`
to avoid formatting the imported production encoders; formatted owned files were
copied back after GREEN.

Toolchain: `nightly-2026-10-26`, rustc `1.101.0-nightly (76456a688 2026-10-25)`,
host `aarch64-unknown-linux-gnu`, LLVM 23.1.4.

Commands executed remotely in the respective snapshot directory:

```sh
# RED: exit 101, E0599 for absent extension APIs / TableError::Manifest.
cargo test -p aluminos-memory --test extensions
# GREEN: exit 0, five tests passed, each exercising both production formats.
cargo test -p aluminos-memory --test extensions
# Freestanding library builds: both exit 0.
CARGO_TARGET_DIR=target-arm cargo build -p aluminos-memory --lib --target aarch64-unknown-none
CARGO_TARGET_DIR=target-x86 cargo build -p aluminos-memory --lib --target x86_64-unknown-none
```

Logs are retained under the isolated directory as `red.log`, `green.log`,
`aarch64-build.log` and `x86_64-build.log`. GREEN completed its tests in 0.02s;
builds completed in 0.17s / 0.20s. The only GREEN warnings concern unused
framebuffer helpers in imported production encoders. No unrelated suites ran.

Validated SHA-256 values:

```text
10ce63039998de7cdc70456a41ece4e8d22fe9c3973170ebf89190b5ecdcd87a  kernel/memory/src/tables.rs
4f62dae9c36af237ba193897daab443b9dc4da00c5677d6bad2d09a961e02d07  kernel/memory/tests/extensions.rs
4d7ff353a7a51cc3797790aad28e47edc202491de19434b80c704f508f00d04b  arch/aarch64/paging.rs
7673f0f4d220dfd9c6f9e892577a1e3b26e503eb1c1aad2300a07c7155ecf7ea  arch/x86_64/paging.rs
```

Coverage includes old descriptors preserved bit-for-bit, repeated extensions,
sparse and shared prefixes, a range crossing a leaf-table boundary, zero-write
preparation, strict full-tree readback, overlapping VAs, cache and permission
aliases, unsupported VAs, arena/write-list/manifest capacity exhaustion, duplicate
new-page identities, changed identities before publication, malformed old
storage, staged children visible before callback, and no-op publication rejection.
The recovery test retains the owner after overlap, unsupported VA, write-plan
exhaustion and arena exhaustion, checks unchanged storage and old coverage, then
successfully retries a valid request.

## Architecture integration and runtime follow-through

The earlier generic-only evidence above is superseded in scope by both owned
Active extension implementations. They retain original coverage, perform explicit
architecture publication/translation maintenance and inspect actual roots before
accepting additions. The numeric API itself still grants no physical authority.
See both architecture MAPPING contracts and
[audited source integration](../audits/2026-10-26-additive-integration.md).

[Runtime evidence](../audits/2026-10-26-additive-runtime.md) records both real
low-VA page writes, duplicate rejection followed by successful extension, ACPI
retention and unchanged final screenshots. Original aggregate failures and the
subsequent host-only wrapper correction are recorded explicitly. No unmapping,
permission changes, reclamation or general post-IRQ mapping support is claimed.

## Native PCI Host stack bound, 2026-10-26

The expanded owned PCI claim ledger and authenticated namespace records exceed
the previous 512 KiB bootstrap call-chain allowance on x86. The launch-only
image timed out after its launch marker; retained ELF main frame is 0x321b8
plus pushes and acpi_guest::start 0x40308 plus pushes, before nested firmware
callbacks and the roughly 192 KiB additive mapper. These exceed 512 KiB.
Splitting noninline Host construction from interpreter execution reduces live
frames, but the linked main 0x321d8 plus interpreter 0x1efe8 plus mapper still
leaves insufficient space. The construction-only frame is now 0x29048.

Request 1 MiB on both targets for this measured finite bootstrap chain. This
uses retained 4 KiB-backed bootloader stack RAM; no geometry, alias or ownership
rule is relaxed. It is an allocation sizing decision, not a new exception.
Scheduler-owned component stacks remain later work and must use their own
measured bounds. Both earlier timeouts remain failures; corrected guest proof
is pending. Do not claim stack exhaustion as independently trapped evidence:
the ELF proves the bound violation and the guest location is consistent with it.

The 1 MiB derivatives pass on both targets (host-stack.TzByQfCB on Spark3 and
host-stack.RtrBOyW4 on Spark2; full paths in ADR0032). The split-only derivative
remains a recorded x86 timeout. No timeout relaxation was used.

## Current native Mesa bootstrap, 2026-11-05

The current-engine Mesa image's linked `kernel_main` frame reserves `0xfe388`
bytes plus six pushes, leaving under 8 KiB of the 1 MiB Limine stack for callees.
The failing boot dereferenced a zero entry in Limine's map below that stack;
QEMU register/stack evidence is retained in
`target/remote-evidence/mind/run.wGs7tptq/`. The retained pre-fix ELF is in
Spark2 invocation `run-1793865282382107982-736606`; its prologue is archived in
`target/ladybird-upgrade/gpu-presentation-bootstrap-frame-before.txt`.

Native Mesa profiles now request 2 MiB, preserving the larger existing browser
profile allowances. Both complete A2000 cycles pass in
`target/remote-evidence/mind/run.Ugzk6jOi/`, including the owned memory transition
and GPU teardown. This is finite-image sizing evidence, not a guard-page trap
or a bound for future compiler output. Native VFIO runs preserve QEMU shutdown
state and capture registers promptly instead of losing an early triple fault
as a later missing GPU marker.
