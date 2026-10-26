# Physical frame owner independent review — 2026-10-26

Scoped approval: no blocking allocator defect found in the reviewed source and
saved evidence. Approve ADR-0014's bounded numeric pool and trusted single-CPU
boot RAM owner, including real allocation and coexistence with the previously
accepted display. This does not accept the broad GOAL.md destination, complete
M1, DMA, runtime mapping/reclamation, SMP, a growable heap or browser memory.

This reviewer read GOAL.md, ARCHITECTURE.md, HACKS.md, ADR-0014, the relevant
implementation/tests and prior display acceptance. No implementation edits,
commits, agents, builds, tests or VMs were run. Only this audit was written;
saved evidence and source hashes were inspected.

## Ownership and caller obligations

- `kernel/src/frame_owner.rs:144` consumes the real Active and a global one-shot
  CAS, including on validation failure. Private Frames/Pages construction keeps
  arbitrary numeric pools from becoming physical-access authority. Classification
  at line 61 validates every map entry, rejects overlap even with excluded types,
  bounds metadata, admits exactly USABLE and subtracts the entire linked image.
  Reclaimable, firmware, modules, framebuffer and unknown classes cannot be issued.
- The unsafe contract at `kernel/src/frame_owner.rs:132` correctly requires
  authentic unchanged boot inputs, no existing users of usable bytes, initialized
  retained heap, sole CPU/interrupt exclusion, permanent backing and no raw aliases.
  It does not pretend that classification alone proves ownership. The actual
  caller at `kernel/src/main.rs:306` uses the original Limine inputs after takeover
  and image-backed heap initialization. ACPI's allowlist at main.rs:80 excludes
  USABLE. Static table arenas (`kernel/src/boot_store.rs:24`) and heap storage are
  image-backed; boot stacks/data remain bootloader-reserved. Existing boot resource
  retention contracts remain in force. No second RAM allocator is introduced.
- `kernel/src/frame_owner.rs:181` splits disjoint fields without exposing the
  pool for mutation. Current safe Active APIs cannot replace mappings or release
  their permanently retained storage. The mutable display borrow is therefore
  compatible with live Pages. ADR-0014 correctly requires any future mapping API
  to preserve this invariant; this approval does not authorize such an API.

## Mapping and slices

`kernel/memory/src/manifest.rs:105` checks gap-free coverage, exact permissions,
memory kind and linear PA identity at every crossed mapping. Checked equal-length
ranges bound its arithmetic. `kernel/memory/src/tables.rs:145` exposes only this
immutable predicate, not activation authority. `kernel/src/boot_memory.rs:8`
requests exactly the HHDM translation with Normal RW/NX attributes. Both Active
predicates (`arch/aarch64/memory.rs:49`, `arch/x86_64/memory.rs:44`) use the retained
final verified tables. Successful takeover freshly inspects actual roots at
ARM line 498 and x86 line 162; the established architecture cache/control checks
give Normal its real WB meaning. This is not merely a VA-presence check.

`kernel/src/frame_owner.rs:38` checks non-null aligned HHDM backing, endpoint
overflow, usize representation and the isize slice limit. Allocation at line 193
first acquires a unique lease, then zeroes all bytes before publishing Pages.
The shared/mutable slice methods at lines 219/229 borrow Pages, so references
cannot outlive the lease or coexist with an incompatible mutable view through
safe code. Pages transitively borrows Frames, preventing owner destruction while
pages live. Numeric range copies grant no dereference or release capability.

## Release and bounded metadata

`kernel/memory/src/frames.rs:98` subtracts reservation unions and coalesces sorted
free extents without silently dropping capacity overflow. Allocation at line 146
preflights occupied/prefix/suffix metadata before mutation and can try a later fit.
Each live lease retains its occupied entry. Drop at line 237 finds that exact
entry and coalesces without inserting, allocating or address arithmetic; it
cannot require another metadata slot. Private RefCell guards never escape and
operations invoke no user callbacks while borrowed. Retain/forget conservatively
keep an entry occupied. No public free-by-address or forged-lease path exists.
The seven numeric tests include full-capacity return permutations, failure
atomicity, reservation unions and later-fit selection. The five production-helper
tests exercise classification and backing without manufacturing fake authority.

## Saved evidence and remaining scope

Both real production guests now pass; runtime is no longer pending for this
focused interaction. Independently read result.txt, serial.log and display-check.txt:

- ARM/KVM: `target/remote-evidence/spark-3/run.8JlVPh7G/logs/run-1793022934545912987-3011726/aarch64-display-1793022944963127666-3011726`.
- x86/TCG: `target/remote-evidence/spark-2/run.DkoBBHsM/logs/run-1793022963985596224-2450010/x86_64-display-1793022974314989568-2450010`.

Both record frame interaction followed by DISPLAY ready and TEST PASS, checked
1024x768 scanout samples, acknowledged QMP quit, no timeout and result Ok(Pass).
The reviewed smoke (`kernel/src/main.rs:382`) checks initial zeroing, 64 KiB
alignment, two disjoint allocations, distinct writes/readback, exact reuse and
zeroing on reuse. The separate page at main.rs:315 retains its pattern across
draw and is checked before the success marker. Existing ACPI, filesystem and
component restart verifiers also pass. Screenshots retain prior display coverage;
this review does not reopen that accepted UI tranche.

SHA-256 comparisons against both saved source manifests match all eleven inspected
implementation/test files: frames, manifest, tables, frame_owner, boot_memory,
main, both arch memory modules, owner tests, numeric tests and manifest tests.
The saved parent log reports numeric 7, manifest 6 and platform 52 passing tests.
Coverage red/missing-API then six-pass evidence at Spark 3
`/home/crab/Projects/AluminOS-runs/frame-coverage.yxEwxRgd` was supplied by the
parent; that remote directory is not mounted locally and was not independently
retrieved here. Both passing guests establish compilation of the real owner,
which host helper tests deliberately exclude. See also the parent's separate
`audits/2026-10-26-frame-runtime.md`.

The original aggregate run remains a failed command despite passing guests:
its transcript records missing zero budgets and an unrelated C++ ABI probe policy
failure. The first policy follow-up still failed on that probe. The corrected
saved `/tmp/aluminos-frame-policy-corrected.log` reports source-policy pass;
the parent identifies Spark 3 `run.LHmj2QDm`, exit 0. The exact new host exemption
in `arch/layers.toml:5` is **toolchains/cxx/probe**, for compile-only host tooling;
there is no runtime personality exemption. This does not approve the C++ toolchain
or personality implementation. Metadata-only corrections do not require another
guest run, and no broader runtime acceptance is inferred from the policy pass.

## Exact unsafe ceilings approved

| File | Ceiling |
| --- | ---: |
| `kernel/src/frame_owner.rs` | 4 |
| `kernel/src/main.rs` | 20 |
| `tests/architecture/src/frame_owner_tests.rs` | 0 |
| `kernel/memory/src/frames.rs` | 0 |
| `kernel/memory/tests/frames.rs` | 0 |

Owner's four sites are acquisition, zeroing and the two slice views. Main's
increase from the previously approved 19 to 20 covers only the real acquisition
call and its reviewed caller preconditions. Existing architecture ceilings are
unchanged; coverage helpers add no unsafe. No spare authority or allowance for
future mapping/DMA/SMP operations is granted.
