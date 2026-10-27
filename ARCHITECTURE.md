# AluminOS architecture: bootstrap status and policy

Read GOAL.md first. The destination is a windowed desktop running native Ladybird
and loading a real HTTPS page, with IME, clipboard and component recovery.
**Owned bootstrap memory and heap-backed filesystem operations are accepted on both targets.**
See `audits/2026-10-26-memory-filesystem-acceptance.md`. Owned component unwind and
two same-boot restarts are also accepted in `audits/2026-10-26-component-unwind-acceptance.md`.
All four bootstrap exceptions are retired. This does
not establish any later milestone or the desktop/Ladybird goal. A passing source
lint alone is never a milestone acceptance.

## Current execution and evidence

Current target work is x86-only by user instruction; Spark1 QEMU use is now
permitted. Preserve ARM source and prior both-target evidence without treating
new x86 results as dual-target acceptance. `ROADMAP.md` records the later finite
tranches: real ACPI/PCI/DMA, cooperative native tasks, owned virtual views, native
TCP/TLS, libc/C++ startup, retained browser presentation and system Interaction.
The fresh ADR0082/ADR0083 x86 commands pass real HTTPS rendering, composition,
clipboard and acknowledged teardown. Its five captures were visually inspected;
the evidence report records exact source/ELF identities and earlier failures. This does not establish general component recovery,
SMP, multiple device implementations or Linux-relative performance.

## Bootstrap acceptance baseline (2026-10-26)

The following baseline describes the earlier accepted bootstrap tranche; later
features and their narrower source/runtime audits are tracked in ROADMAP.md.

The present code contains Limine entry paths for aarch64 and x86_64, a no_std Rust
bootstrap, pinned uACPI barebones table discovery behind Rust/C FFI, firmware-table
parsing, serial register traits with PL011/16550 implementations, board selection
and board-specific test exits. See kernel/src/main.rs, firmware/acpi/INTERFACE.md,
drivers/serial/SPEC.md, arch/aarch64, arch/x86_64 and board/.
Owned 4KiB active tables, retained ACPI storage, a bounded heap and a native RAM
filesystem are verified by the sixteen-image guest matrix. Evidence is recorded
in `audits/2026-10-26-filesystem-memory-matrix.md`.

The trusted boot runtime catches real Rust panics around an owned filesystem
graph, drops it, verifies heap reclamation and restarts fresh state on both targets.
There is no general component loader, per-component heap or concurrent supervisor. There
are no interrupt, timer or SMP interfaces yet. The existing serial trait is not
a completed device-class architecture. General frame allocation, scheduling, DMA,
persistent storage, network, interactive window policy, personality and Ladybird remain pending.
A safe retained scene/CPU renderer presents actual framebuffer panels on both targets;
the twenty-image matrix and matching QMP captures are accepted in
`audits/2026-10-26-display-final.md`. Input and text are not implemented.
No benchmarks or performance claims exist at this stage.

Native components must share one address space and privilege level, use typed
ownership-based function calls, and avoid serialized native IPC. POSIX belongs
only in the personality for foreign applications. C uACPI is an explicit firmware
library boundary; it is not permission to implement native system services in C.

Architecture-specific runtime code is confined to arch/aarch64, arch/x86_64 and
board/. Host tooling may select targets; cfg(test) is allowed. Limine and uACPI
are required on both platforms. Primary: aarch64 QEMU virt, KVM, spark-3.
Secondary: x86_64 q35, TCG, spark-2. See GOAL.md's current scope
override for precedence over older platform assumptions.

Strictly 4KiB pages are required and verified after owned-table takeover on both
targets. Inherited boot mappings are replaced before heap use. BOOT-4K,
BOOT-STATIC and BOOT-UNSAFE are retired with independent approval; their old
assumptions may not be reused for runtime drivers or components.

## I1–I12: evidence and remaining work

| Invariant | Current evidence / automated scope | Pending acceptance |
| --- | --- | --- |
| I1: one address space, direct calls | Native service traits and genuine x86 browser/C++ execution use direct calls; no process transport was added | Whole-image trap audit and call benchmark; no ≤20 ns claim |
| I2: typed ownership | Owned frames/mappings, device/DMA leases, HTTP events, browser task captures and Interaction batches | End-to-end copy accounting and general exchange lifetime proof; current network/presentation paths copy |
| I3: restartability | Accepted owned filesystem panic cleanup and two restarts; native thread join/reclamation | Browser Exit quarantines the component and halts; application kill/reload and general restart remain absent |
| I4: device-class traits | Serial pair; input/net/display interfaces and genuine x86 virtio input/net plus framebuffer use | Block/audio classes and second input/net/display implementations with conformance suites |
| I5: address/DMA types | Distinct address domains; actual-root inspection; device-bound DMA; x86 owned map/protect/unmap and retired reservation reuse | Broader DMA platforms, mapping fault probes and general runtime acceptance; finite capacities remain |
| I6: platform isolation | Board-specific launch attestation, ACPI/PCI inventory and architecture backends have scoped reviews | Whole-current-tree audit of platform assumptions and removal/replacement of QEMU board |
| I7: retained scene graph | Geometry/images/clips and CPU renderer; genuine browser surface and system preedit in actual QMP captures | System and genuine browser resizing have x86 guest proof; launcher, broader node/output coverage and alternate renderer acceptance |
| I8: directly called services | Native filesystem, network/HTTP and system IME/clipboard use typed calls and owned results | General session/capture services and cross-application interaction |
| I9: specification-driven drivers | Serial SPEC and architecture SPECs; later drivers have normative ADR references and scoped reviews | Per-driver SPEC.md coverage and complete conformance/fence audit |
| I10: personality-only POSIX | POSIX encoding resides in personality adapters; native backend contract uses typed capabilities | Native contract extracted inward in ADR0084; kernel image still explicitly composes personality crates and needs a separate enforced boundary |
| I11: bounded unsafe | Exact source ceilings and scoped audits; latest x86 command passes source policy | Independent review of ADR0083 retirement change and whole-current-tree review; lexical count does not prove safety |
| I12: measured performance | Allocator/font measurements diagnose one bottleneck | No Linux-relative benchmark suite, thresholds or hot-path performance acceptance |

This table records current evidence, not milestone acceptance. The detailed
[completion-gap inventory](audits/2026-10-27-goal-gap-inventory.md) distinguishes
the passing finite x86 demo from the original larger acceptance contract.

## Executable source policy

Run from any directory with Python 3.11 or newer:

```sh
python3 /home/crab/Projects/AluminOS/scripts/arch-check.py
python3 /home/crab/Projects/AluminOS/scripts/test-arch-check.py
```

The parent harness owns cargo xtask integration. `--root PATH` selects a checkout
or regression fixture. Exit 0 means only the implemented bootstrap source checks
passed; failures exit nonzero. The tool never claims all native invariants hold.

arch/layers.toml declares the current milestone, exact crate dependency allowlists,
host tooling exceptions and vendored source provenance. New crates fail closed
until registered. Cargo dependency tables (including target, build and dev tables)
are inspected and package renames resolved. The present direct manifests are
supported; member dependencies with `workspace = true` fail closed, including
allowed aliases and paths, until workspace inheritance has explicit policy support.
Unused declarations in a virtual workspace manifest are not resolved or checked.
This is not a resolved Cargo graph or transitive
supply-chain audit. Native serialization crate names are a narrow warning fence,
not a proof of owned communication. The current `kernel` image crate explicitly
allows personality dependencies and instantiates their adapters. The reusable
memory/platform/scheduler cores do not have those dependencies, but that alone
does not satisfy the original blanket inward-dependency rule. ADR0084 now owns `NativeServices` in dependency-free `services/native`; the libc
runtime re-exports it and the native backend imports it directly. Its API is
typed and has no native fd/errno dispatch. A separate image composition boundary
still requires a structural change and review. The present allowlist pass must
not be reported as proof that I10 is complete.

unsafe_budget.toml records exact initial numeric ceilings per source file, a finer
subdivision of each crate's budget. It counts `unsafe` tokens in declarations,
blocks and attributes, including tests and host Rust. Comments and literals are
masked, including nested block comments and raw strings. Decreases pass; do not
regenerate higher ceilings to make a failure disappear. Increases need an ADR
and independent review. Zero-budget files need an entry too; removed files leave
stale-entry errors. This does not measure C/assembly risk or enforce the future
forbid(unsafe_code) requirement in ordinary native crates.

Only the explicitly registered vendor subtree is excluded from first-party source
rules. Its upstream URL and pinned revision must occur in its provenance document,
and its license must exist. Unregistered vendor source fails. The local C bridge
is not vendor-exempt. These checks do not hash upstream contents, verify license
terms or review patches; vendor README/patch review remains mandatory.

The lexical architecture check catches target dispatch identifiers and assembly
outside the allowed platform/host paths; cfg(test) remains valid. Generated output,
macro expansion, dynamically included source, foreign build dependencies and Rust
semantics are not inspected. Only checkout-root `target/`, `.git/`, `__pycache__/`
and `.venv/` directories are excluded as output or metadata; source must not live
in these reserved roots. Identically named nested directories are checked,
including source budgets and crate registration. Custom output locations are not
automatically exempt. This lint is intended to expose common drift, not resist
an adversarial change to policy or prove hardware behavior.

HACKS.md contains one JSON ledger. Expiry is inclusive: at current M1, an M1 hack
fails. The declared stage must advance before next-milestone work. The checker has
no trusted history, so it cannot prevent lowering current_milestone or extending an
expiry in an edit; review must reject such changes without actual justification.
No ledger entry suppresses source-rule errors. Deletion requires the actual fix.

## Decisions and review

ADRs 0001–0005 are accepted for the M0 bootstrap scope only, including the pinned
uACPI barebones/SPCR choice, q35 injection, static single-CPU scratch mappings and
bootstrap panic policy. See adr/0001-single-address-space.md,
adr/0002-component-model.md, adr/0003-firmware-and-platforms.md and
adr/0004-bootstrap-memory.md. Independent acceptance is recorded in `audits/2026-10-26-bootstrap-final.md`.
ADR-0006 is accepted for the verified owned-memory bootstrap. ADRs 0007/0008
cover the RAM filesystem and bounded heap. ADR-0009 and the component unwind
acceptance audit resolved BOOT-ABORT for owned filesystem cleanup and restart.
Later thread-aware application recovery remains unproven. Native browser
execution now has the finite x86 evidence above; the earlier scoped retirement
does not establish browser recovery.

## Policy verification record — 2026-10-26

Tests were written first and run on spark-2 in the isolated directory
`~/Projects/AluminOS-policy-tests`. The first 13 tests failed because the checker
was not yet implemented. After implementation all 13 passed, along with the
repository source-policy check. The final expanded suite has 16 fixture tests,
covering forbidden/allowed architecture placement, cfg(test), expired and newly
reached milestone hacks, unsafe growth/new files/literal masking/decreases,
POSIX identifiers, reverse personality dependencies, renamed serialization
packages, unregistered vendor source, provenance omissions and malformed ledgers.
Final spark-2 run: **16/16 tests passed** (0.351 s); repository source-policy
check passed. No QEMU build,
benchmark, desktop test or M0 acceptance is claimed by these host policy checks.
