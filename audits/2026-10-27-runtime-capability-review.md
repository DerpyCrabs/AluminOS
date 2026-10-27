# Runtime feature-identity follow-up review — 2026-10-27

## Scope and result

No blockers found in the scoped source changes under the existing sole-PE,
no-migration, stable higher-EL contract. Reviewed only the new
`capture_with_identity` / `capture_runtime` split and its ARM runtime/mapping
call sites, plus the two duplicate zero-fill removals in
`kernel/src/personality_backend.rs`. The completed incremental-table review in
`audits/2026-10-27-incremental-tables-review.md` was read for scope/context and
was not repeated. No implementation edits, builds, tests, agents or commits.
Parent retains Spark3 execution and integration verification. Line references
refer to the working tree inspected during this review.

## Fresh observations and retained identity

- `arch/aarch64/memory.rs:226-258` retains full `capture()` and reuses only
  `mmfr0` and `mmfr3` when an admitted State is supplied. CurrentEL, TCR_EL1,
  SCTLR_EL1, MAIR_EL1, both TTBRs, SP, VBAR_EL1 and DAIF still come from fresh
  instructions on every call. The asm omits `nomem`, preserving the existing
  compiler memory-ordering boundary around publication. `same_controls`
  (`261-274`) retains equality checks for mutable controls/roots/vector/mask;
  SP is freshly observed but checked for alignment, not equality, as before.
- `arch/aarch64/runtime.rs:432-452` additionally reads VBAR and SPSel afresh;
  the runtime State comparator (`426-429`) retains vector, SPSel and memory
  control checks. The duplicate VBAR observations are unchanged in principle
  and are safe under the serialized, masked, no-asynchronous-reconfiguration
  contract. Runtime check (`118`), mapping entry (`372,389`) and restoration
  (`399,403`) use their privately captured IRQ/fatal baseline identities.
- Mapping extension reads current controls before and after publication
  (`memory.rs:168-172,198-207`); owned change does likewise
  (`mapping_owner.rs:215-219,258-264`). Both use `self.mapping_state`, captured
  by the full post-switch observation (`memory.rs:694,722`), rather than
  accepting caller-supplied feature numbers. Existing root/control checks,
  DAIF admission and postfailure quarantine remain present. Incremental table
  mechanics are outside this follow-up review.
- Feature stability is an explicit environmental premise, not runtime
  detection: `memory.rs:227-230` states no migration/hotplug/EL2 feature
  reconfiguration; takeover (`576-586`), extension (`137-144`),
  `arch/aarch64/TRANSITION.md:47-54` and runtime initialization
  (`runtime.rs:80-86`) supply the existing sole-PE, stable higher-EL and
  no-migration obligations. Caching architectural/virtual CPU feature identity
  is valid under those obligations. It would not detect a hypervisor changing
  the guest feature model after admission; that violates the stated contract.

## Full captures and authority boundary

Boot preparation and post-switch capture remain full (`memory.rs:473,694`).
Runtime initialization captures both fatal and IRQ states fully
(`runtime.rs:93,96`). Probe begin/end (`memory.rs:283,296`) and preactivation
rejection diagnostics (`arch/aarch64/memory_probe.rs:146`) still call full
`capture()`. The optimization does not replace those admission/probe reads.

No new public constructor or safe numeric authority path was introduced.
Memory State and capture helpers are `pub(super)` (`memory.rs:214,226,231`),
with feature/control fields private; `capture_with_identity` is private.
Runtime State and both wrappers are private (`runtime.rs:414,432-434`), and
Runtime/Active retain private baseline fields. Copying an internal State
does not expose an external capability to forge a Runtime, Active or mapping
owner. Public unsafe initialization/extension obligations remain necessary.

## KVM source qualification

Inspected the versioned upstream [Linux v6.8 ARM64 KVM sys_regs.c](https://github.com/torvalds/linux/blob/v6.8/arch/arm64/kvm/sys_regs.c#L1624-L1636).
`access_id_reg` is an ID-register trap handler: guest reads obtain
`read_id_reg`; guest writes go to `write_to_read_only` (`1624-1636`, with
the rejection helper at `67-72`). `ID_DESC` selects this access handler
(`2081-2084`); the MMFR0 and MMFR3 descriptors use it through ID_WRITABLE
and ID_SANITISED (`2334-2351`). ID_WRITABLE concerns userspace configuration,
not permission for guest MSR instructions (`2075-2079,2105-2112`). This
supports the motivation to avoid repeated feature-read traps, but does not
establish the deployed host kernel version, observed trap frequency, or timing
improvement. Host/userspace feature reconfiguration is excluded by the
contract, not disproved by guest-write rejection. The initial web fetch timed
out; the same versioned raw source was then successfully fetched for inspection.

## Zero-initialization guarantee

Both removals (`kernel/src/personality_backend.rs:589-595,688-694`) allocate
through the production `Frames` reference (`430`) and immediately transfer the
returned Pages to publication. `Frames::allocate`
(`kernel/src/frame_owner.rs:202-217`) obtains an exclusive lease, validates its
complete backing extent, and executes `pointer.write_bytes(0, backing.length)`
before returning Pages. This applies on every successful allocation, including
reused pages; it does not rely on initially clean boot RAM. Frames/Pages have
private fields and authentic acquisition requirements. Publication
(`personality_backend.rs:510-518`) maps those initialized pages and optionally
protects them read-only; neither removed fill supplied a distinct guarantee.
No intervening caller byte access exists at either removal site. Removing the
second full zeroing therefore preserves initialized-zero contents on exposure.

This is source evidence only. Spark3 behavior, runtime performance and hardware
execution are not asserted by this review.
