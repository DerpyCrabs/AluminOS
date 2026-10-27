# Fill admission corrective review — 2026-10-27

Scope: new early admission in `arch/aarch64/mod.rs`, reused fatal vectors in
`transition.rs`, and ADR0101 follow-up against prior native-fill review F1.
Source review only; no builds, tests, guest execution, delegation, or repetition
of the algorithm/copy/mapping audit.

## Disposition

No source blocker found. F1 is closed for the stated existing sole-PE platform
with a valid loader stack and stable, trusted higher-EL behavior. This is
conditional source approval, not evidence that the corrected guest passed or
that the eventual strong `memset` alias resolves correctly. Keep those parent
adoption gates.

## Focused checks and limits

- **Reach:** entry uses `ADRP` plus `ADD :lo12:`, not the ±1 MiB `ADR` form.
  The vector address therefore has signed ±4 GiB page-relative reach. Both
  symbols belong to the linked image's `.text`; linker placement preserves the
  vector's 2048-byte alignment. The candidate call uses `BL` (±128 MiB direct
  reach; a linker thunk may extend it). The vector loops branch within their
  own slots. No low alias or absolute low address is used during admission.
  Source establishes the correct address forms; no corrected linked image was
  verified here. Parent must retain final relocation/disassembly evidence for
  the actual vector address and call target, including any thunk.
- **ABI and saved VBAR:** the pinned leaf calls nothing, uses no stack, and
  touches only caller-saved x1..x5/q0 and flags while retaining x0. In particular
  it preserves x19 holding inherited VBAR. `_start` need not preserve an incoming
  x19 for a caller: it never returns. SP remains 16-byte aligned across the
  256-byte reservation and call; SP and VBAR are restored before `kernel_main`.
- **Stack extent:** with S the inherited SP, the probe owns `[S-256,S)` under
  the loader's valid writable Normal-memory stack contract. Alignment checking
  alone does not prove that extent. `kernel/src/main.rs` requests at least
  1 MiB of loader stack; honoring that request and providing initial downward
  stack space remain loader premises, not facts inferred from boot-state SP.
  The leaf has no additional frame. This introduces no requirement for a
  separate mapping or a VM-specific stack.
- **Admission and exceptions:** the zero-valued 256-byte call reaches DUP,
  SIMD stores and DCZID; when DCZID advertises permitted 64-byte ZVA it also
  executes ZVA for every admitted 16-byte stack residue. Otherwise subsequent
  calls take the same capability fallback under stable platform controls.
  The VBAR write is followed by ISB before the probe. All 16 reused slots mask
  DAIF and branch forever without stack/data access or WFE/WFI. EL1 probe faults
  therefore cannot resume into Rust. Higher-EL traps remain subject to the
  explicitly trusted higher-EL contract: this cannot force an intercepting EL
  to reject, resume correctly, or keep permissions stable later. ADR0101 now
  states that scope; a successful probe is not a proof for arbitrary hypervisors.
- **Initial capture:** the successful path passes true for aligned SP, restores
  inherited VBAR and SP, leaves DAIF masked as required on entry, and does not
  modify SCTLR, TCR, MAIR or TTBRs. `kernel_main` still captures boot state first;
  that capture samples its own SP and does not claim an entry-stack extent.
  CPACR enablement already preceded Rust in the old path. The new scratch writes
  and caller-saved SIMD/register changes do not change the captured paging inputs.

F2's raw `0x100`, `-256`, and `-1` cases are present in the correctness loop;
execution remains the parent's gate. ADR0101 now limits exact-guard evidence to
16 KiB and explicitly avoids an exhaustive large 64-byte-residue claim, closing
F3's documentation objection without claiming new empirical coverage.
