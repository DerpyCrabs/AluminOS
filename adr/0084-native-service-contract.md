# ADR0084 — Own service contracts in the native layer

Status: implemented and focused x86 verification complete; independent review
pending. No milestone, whole-goal or new guest acceptance is declared.

## Problem and decision

The goal-gap inventory found `NativeServices` defined in
`personality/libc/runtime/src/native.rs`, while the concrete native backend
imported it from that personality crate. Although its API was typed and excluded
native fd/errno dispatch, the dependency direction contradicted I10.

Move the declarations unchanged into the dependency-free `no_std` crate
`services/native` (`aluminos-native-services`). The libc runtime depends inward
and re-exports the exact contract through its existing `native` module. The
native backend and thread adapter import the native crate directly; Cxx/browser
image wiring also names its native types directly. Existing personality callers
keep their source and Rust type/trait identity, with no conversion or duplicated
unsafe implementation. Kernel activation features select the new dependency
alongside the existing adapter.

The contract source is byte-identical to the old source after removing only the
new crate attributes. Existing safety contracts, value layouts and behavior are
unchanged. No new operations, authority producers, fallback providers or runtime
state were introduced. The current native API is intentionally not split into
many smaller traits during this move.

## Policy and limits

The new crate has an empty dependency allowlist. Its four existing unsafe sites
move with it: three implementor contracts and the uninhabited unavailable-mapping
implementation. The old re-export module's ceiling falls from four to zero;
total production unsafe count is unchanged. The new compatibility test has zero
unsafe sites. All other budgets are unchanged.

`cargo xtask arch-check` now also runs the narrow contract-direction regression;
it checks the dependency-free contract, sole re-export and direct backend/thread
imports. This is a concrete regression gate, not a semantic whole-program
architecture proof.

The `kernel` **binary composition crate still depends on personality runtimes**.
This ADR does not rename that exception out of existence, claim the blanket I10
rule is satisfied, or authorize native core crates to depend outward. Separating
image composition/adapters from reusable native implementations and enforcing
that graph remains necessary. The service contract now provides an inward seam
for that work without changing behavior in the live browser.

## Verification

All execution occurred on isolated Spark2 checkout
`/home/crab/Projects/AluminOS-runs/native-contract.SpLtbNwI`, at most eight jobs.
No ARM target build, local build/test, QEMU or subagent was used.

- Structural regression failed before the native-owned crate existed.
- 16 existing libc runtime tests plus one new type/trait identity test passed.
- 14 production-backend/helper/actual-export tests passed.
- Native crate x86 freestanding compilation passed.
- Actual `test-browser` x86 release link passed in 18.99 seconds with the same
  immutable C++ input archives as the last passing guest; layout check passed.
- All 355 exported `aluminos_` symbols match that guest ELF; no strong undefined
  symbols remain. Symbol equality does not imply binary equivalence.
- Source policy and the integrated xtask policy path passed.

The first policy invocation correctly rejected a generated Rust file under a
nested test `target/`; its failure is retained. Moving only generated output
under the checkout-root `target/` resolved it without changing policy.

[Reproduction, source identities and original logs](../tests/native-contract/README.md).
The previous browser guest remains evidence for its exact source, not execution
of this new ELF. A fresh guest is deferred until a behavioral integration change
justifies it; this change preserves declarations and passes the affected tests,
actual link and ABI symbol comparison.
