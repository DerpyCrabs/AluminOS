# In-progress owned-store evidence

No activation claim. These changes follow preparatory commit e0cfec1 and are
pending independent review and actual-root guest integration.

Parent tests ran on spark-3 only, isolated `~/Projects/AluminOS-owned-store`.
The initial owned-store test was first introduced with no implementation and
failed loading the missing module. After adding the permanent one-shot final
arena it passed. A separate transition-arena test then failed on missing
`transition_virtual_extent`/`take_transition`; after adding a disjoint permanent
8-page arena, both tests passed. They check identity, access bounds and permanent
acquisition after dropping the token. Host numeric identities are explicitly
fictional; they do not prove hardware physical backing.

The final arena has 512 pages (2 MiB); the transition arena 8 pages. Both reside
in image BSS and require validated image translation and permanent retention.
Exact topology preflight must reject capacity exhaustion. There is no free or
reacquisition operation. Hardware-facing reads are volatile; the consuming
verified wrapper prevents further safe mutation through the store token.

A new builder test first failed on missing `root_physical_address` and
`inspect_roots`. After implementation, `cargo test -p aluminos-memory --test
tables` passed all 14 tests. The new check rejects mismatched readback roots and
observes descriptor corruption after initial verification. The caller must still
read actual hardware registers and execute correct invalidation; numeric inputs
cannot prove those actions.

ACPI ownership implementation has its own firmware/acpi evidence. Parent changed
kernel construction to a stack allowlist copied by ACPI, removing the old static
mutable region scratch. ACPI tests and both kernel target builds passed on
spark-3. A policy check correctly remains red for new unreviewed unsafe ceilings
and currently unintegrated architecture transition modules. This is partial
evidence, not a green aggregate matrix or permission to waive the gate.

The numeric kernel boot adapter (`kernel/src/boot_memory.rs`) gained tests before
`prepare` existed: the Spark-3 host test failed unresolved import. After adding
bounded normalization, both `boot_inputs` tests passed. It requires image-only
classification for image bytes, checks linker extents and translates only within
the image, rejects unaligned inputs, and omits module/padding portions outside
the linked image. Firmware classification still requires the parent's retained
ACPI allowlist; no raw numeric input establishes physical authority.

Both takeover facades and kernel wiring compiled for both freestanding targets
on spark-3. This is not execution evidence. The verifier was introduced against
retained pre-takeover ARM serial output and failed its missing-proof assertion.
It is now wired into the ordinary harness for both positive and deliberate-fail
boots; neither variant may pass without post-switch mapping and ACPI evidence.

The production architectural predicate tests were moved into a dedicated host
integration package `tests/architecture` with dev-only memory/ACPI dependencies.
The memory core's native dependency list stays empty. First integration failed
missing host wrappers; adding wrappers exposed the ACPI dependency needed by the
ARM facade, so the host package was separated instead of adding firmware to the
native memory core. `cargo test --offline -p aluminos-platform-tests` on spark-3
then passed all 18 tests (15 x86 cache/control/fault-resource, 3 ARM facade).
Normal xtask host checks include this package. No privileged capture/activation
function executes in these tests.

The QEMU x86 argument regression was extended to require a fixed genuine Intel
CPU model and failed without `-cpu Nehalem-v1`; it passed after adding the option
on spark-3. The supported Intel cache model and first pinned-CPU guest remain
separate runtime acceptance conditions. Existing x86 default-model boot results
do not validate this new configuration.
