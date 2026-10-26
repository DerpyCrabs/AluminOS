# Bootstrap hack ledger

The single JSON block is executable policy. `arch/layers.toml` declares the
current milestone. Expiry is inclusive: an M1 entry fails at M1. Advance the
stage before runtime-component implementation; do not move expiry to silence it.

BOOT-4K, BOOT-STATIC and BOOT-UNSAFE were resolved by owned active mappings,
permanent retained ownership and reviewed trusted boundaries with safe native
crates. Their retirement is approved in
[audits/2026-10-26-memory-filesystem-acceptance.md](audits/2026-10-26-memory-filesystem-acceptance.md).
Static backing is not itself a shortcut when exclusive ownership and permanent
retention are explicit. Reclamation, IRQ/SMP and component ownership remain
separate work; bootstrap heap/FS success does not establish them.

```json
{
  "version": 1,
  "hacks": [
    {
      "id": "BOOT-ABORT",
      "what": "Workspace panic=abort and kernel panic halt apply only to bootstrap, not restartable applications.",
      "why": "There is no component runtime, component heap ownership, loader or unwind boundary yet.",
      "invariants": ["I3"],
      "expires": "M1",
      "removal": "Scope abort to irrecoverable bootstrap and provide tested component unwind/restart boundaries before introducing runtime components.",
      "adr": "adr/0002-component-model.md"
    }
  ]
}
```

q35 SPCR injection and barebones uACPI remain explicit platform/bootstrap choices
in ADR-0003, not claims of a complete ACPI runtime. BOOT-ABORT still blocks M1
acceptance. No performance, desktop or browser completion follows from these
retirements. New trusted authority requires review and exact unsafe budgets;
ordinary native component crates must forbid unsafe code.
