# Owned virtual views: implementation self-audit

Scope: ADR0067 x86 implementation. This is the implementer's source audit, not
independent acceptance. Parent owns Host/personality wiring, policy updates and
QEMU permission-fault/guard/release checks. No ARM source was edited or built.

- **I1/I2/I8/I10:** `arch/x86_64/runtime.rs:262` accepts genuine Pages and typed
  layout/access resources by direct call. No serialization, daemon, trap ABI,
  POSIX flags or numeric mapping authority. Host patch gates by existing
  `test-cxx` feature, not architecture dispatch in shared code.
- **I5 ownership:** `arch/x86_64/mapping_owner.rs:37` has only private fields;
  `:115` consumes the Pages into ManuallyDrop before any mapping publication.
  No HHDM accessor exists. `:162` extracts Pages only after every successful
  unmap and actual-root verification. Leaked handles retain leases deliberately.
- **Bounds and guards:** `mapping_owner.rs:102` verifies full reservation vacancy,
  `:114` advances the exclusive cursor before publishing; `memory.rs:115`
  rejects legacy mapping extensions throughout that window. Layout excludes
  guard pages from every descriptor plan. No caller numeric VA enters this API.
- **Alias/W^X:** `kernel/memory/src/manifest.rs:137` explicitly separates owned
  NX view aliases from strict ordinary insert. Executable owned views reject;
  global writable/executable physical alias rejection remains. RW HHDM is
  retained internal backing, not a claim of physical RO or isolation.
- **Exact changes:** `kernel/memory/src/tables.rs:974` requires exact manifest
  membership, Normal backing and NX permissions. It reencodes only the recorded
  leaves; mismatched/partial intentions reject. `:423` permits retained empty
  tables but preserves unique reachability, exact identities and leaf checks.
- **Architecture publication:** `mapping_owner.rs:187` supplies x86 hardware A/D
  bits and performs real MOV CR3 even if Store publication rejects. `:196` checks
  actual controls/root/cache state and fatal resources before committing owner
  proof. `kernel/src/boot_store.rs:348` prechecks every destination; `:366` uses
  aligned volatile stores. Shared storage contains no x86 mask/encoding policy.
- **I3 failure:** `mapping_owner.rs:137` invalidates the capability before staged
  protection. Any later failure leaves it quarantined; release errors cannot
  drop the actual lease. Runtime marks itself poisoned on failed operations.
  Recovery/restart is deliberately not claimed. Parent guest checks remain.
- **I4/I6/I7:** no device, board, framebuffer, renderer or discovery changes.
  The constant window is virtual allocation policy, not fixed hardware discovery.
- **I11:** proposed exact budgets: memory 16, runtime 19, owner 8, Store 12,
  removal tests 4; generic tables/manifest 0. Parent must apply/review them.
- **I12:** no throughput/copy benchmark claim. File population happens before
  transfer in personality; page-table updates do not copy payload bytes. Full
  bounded inspections per chunk are a known cost. Retained table arena and VA
  cursor are finite, explicit limits rather than reusable-resource claims.
- **Hack ledger/design:** HACKS.md has no pending expiry. No new hidden shim or
  fake service is introduced. The compile-only probe is an isolated evidence
  root, not production behavior. Partial operations, PROT_NONE, demand paging,
  executable aliases and reclamation of empty tables remain explicit future work.

The initial isolated source-policy scan reported exactly the five new/grown unsafe
budget entries for this work; remaining diagnostics belonged to already present
browser-runtime/filesystem archive registration. No source-placement or POSIX
leak diagnostic arose from this implementation. Policy is deliberately not
edited by this sub-agent. Independent source review must precede guest fault
acceptance and ADR acceptance.

The final source scan also includes ongoing parent integration. It still fails
on budget/registration work, including parent Cxx/personality/HTTP additions; see
`owned-vm/evidence/architecture-final.log`. No policy-pass claim is made.
