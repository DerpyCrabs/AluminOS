# Interrupt source review — 2026-10-26

Disposition: **changes required for the shared architecture boundary below. No additional concrete IRQ/timer safety blocker found under the documented sole-CPU, permanent-ownership contracts. No activation acceptance.**

Reviewed `kernel/platform/`, both architecture `interrupt.rs`, `time.rs` and `INTERRUPTS.md` files, `tests/architecture/src/interrupt_tests.rs`, and ADR-0019. Only this audit was written. No builds, tests, VMs or agents were run. Unsafe inventory used only the existing policy script's comment/string masking function, without invoking its checker.

## Blocker

**B1 — ITS allocation/address policy is implemented in the shared crate.** `kernel/platform/src/lib.rs:183–188` requires 64 KiB-aligned VA/PA, allocation lengths divisible by 64 KiB, and an end address at or below 2^48. These are the ARM ITS backend's selected table/address constraints, not generic retained-memory safety requirements. They execute in the shared constructor for every backend. This violates the explicit requirement that the shared crate contain no architecture code; absence of `target_arch` and assembly does not establish that separation.

Move those constraints to an architecture-owned table constructor or to ARM ITS validation before publication. Keep nonempty extent and checked pointer/address arithmetic in the shared token. Preserve the current rejection of unsupported ITS buffers. The shared-layer test currently checks only dispatch/assembly strings and therefore does not establish this requirement. This is a source-layering blocker, not a claim that the current constraints permit memory corruption.

## Focused safety assessment

- **ARM entry:** vector slots 1 and 5 select the IRQ body; the other slots terminate without stack access. The stack-preparation leaf changes SPSel without stack accesses, installs the owned 16 KiB SP_EL1 stack for EL1t, and restores the caller's bank. EL1h keeps its live stack. The handler saves/restores all six registers it touches in a 48-byte aligned frame; no compiler calls, FP/SIMD or TLS accesses occur. Hardware exception return restores interrupted PSTATE/PC and stack selection. Permanent mappings and stack headroom remain explicit constructor obligations.
- **GIC wired IRQs:** initialization masks/clears sources, selects affinity routing and combined EOI/deactivation. The handler masks wired sources and waits for RWP before EOI. The physical timer path checks ISTATUS before disabling the compare, so a stale interrupt does not disable a future compare. Counter updates have one IRQ writer with IRQ nesting disabled. Foreground binding changes do not share the handler's priority/configuration RMW registers.
- **ITS/LPI:** owners enter `ManuallyDrop` before hardware publication; early errors retain them. Buffer clearing, publication barriers, attribute readback, bounded command completion, INV/SYNC and poison-on-command-failure are explicit. Each completed command releases its queue slot before reuse. LPI properties begin disabled; MSI messages use the discovered translator PA and EventID. Source transport masking, coherent DMA provenance and initial hardware quiescence are caller obligations, not facts proven by the token. GITS_TYPER.ID_bits limits EventIDs, so its comparison to `event_bits` is appropriate; the distributor INTID-width check separately covers the chosen LPI range. See [Arm IHI0069E, ITS commands and register descriptions](https://documentation-service.arm.com/static/6012f19b4ccc190e5e681252).
- **x86 entry/routing:** the assembly saves all registers it modifies and returns with IRETQ; spurious vector 255 skips EOI. Existing exception gates are retained. IF-preserving guards cover selector/window pairs and complete wired bind/mask/unmask operations, including nested guards. Wired vectors, MSI vectors and timer vector are disjoint. Low/level SCI encoding is supported; correct FADT/MADT routing remains the parent's responsibility. MSI uses physical destination/fixed delivery, and unsupported controller-side MSI masking returns an error.
- **Timers:** conversions use checked wide arithmetic and round deadlines upward. ARM rejects excessive future signed-counter distances and clamps overdue deadlines; x86 maps zero to tick one instead of cancellation, requires complete CPUID.15 frequency evidence and uses actual deadline MSR writes. APIC MMIO-to-deadline ordering is explicit. Neither cancel API promises to retract an already accepted IRQ.
- **Shared mechanisms:** no registers, assembly, target dispatch or architecture barrier implementations occur in the shared crate. Its volatile widths, retained owners, counters and conversion arithmetic are suitable shared mechanisms. B1 concerns the additional hardware-specific constructor constraints.

## Exact unsafe inventory and approval

Counts include unsafe declarations, blocks and attributes after masking comments/literals. Approve the following exact architecture-file ceilings for the reviewed sites/contracts, with no spare capacity; this does not waive B1 or authorize activation:

| File | Observed | Approved ceiling |
| --- | ---: | ---: |
| `arch/aarch64/interrupt.rs` | 31 | 31 |
| `arch/aarch64/time.rs` | 6 | 6 |
| `arch/x86_64/interrupt.rs` | 32 | 32 |
| `arch/x86_64/time.rs` | 6 | 6 |
| `tests/architecture/src/interrupt_tests.rs` | 0 | 0 |
| `kernel/platform/src/lib.rs` | 20 | withheld pending B1 |

Architecture sites implement the documented privileged register/assembly boundaries, retained MMIO accesses and binding creation. Recheck any changed sites after moving validation; these numbers do not approve unrelated additions or policy exemptions. `unsafe_budget.toml` was not edited.

Reviewed source SHA-256 identities:

```text
kernel/platform/src/lib.rs 595c2c0721ff7f64e63e89010628dad626b69723fee2460ea6661e5a5f4e9300
arch/aarch64/interrupt.rs 12f1d51b6f7666a732a6e4a9dbeb0cddcd3b52c6a3d0479785c0a6e677b996f1
arch/aarch64/time.rs 42ddd04e42ad35ddf276f8d681a0d9dc85446eab55633347f13d99cf9d687d72
arch/x86_64/interrupt.rs 81f4b2b35cd3eacf2edaa392c27f02c0c6532b2fc51cbd07475b2228de4f5731
arch/x86_64/time.rs 20ed552733f99f004fb0b91b93a4b398492d19e5dc804f8a550785fa42fe71fd
tests/architecture/src/interrupt_tests.rs e1bfb7e4a5e06511b72522d643badf0f201fc7cf600b9173be4cc563d33c428a
```

## Evidence limits

ADR-0019 reports both target links, eight focused host predicates, a rounding mutation failure and linked-entry inspection at `spark-3:/home/crab/Projects/AluminOS-runs/irq.RxuJsdyD`. This review read that saved report; it did not independently retrieve or rerun its artifacts. Source-string tests are limited structural checks, not execution proofs. Actual EL1t entry, timer arm/cancel/rearm, wired mask/EOI, SCI, MSI-X/LPI delivery and FP/TLS continuity remain unaccepted. Parent-owned mapping/DMA integration and guest evidence remain required; no activation or production uACPI acceptance is granted.
