# Bootstrap hack ledger

The single JSON block is the executable ledger. `arch/layers.toml` is the
current milestone authority: **M0 bootstrap**, accepted with these exceptions; not a later-stage declaration.
Advance it before starting M1 work. An entry expires when current >= expires;
there is no warning-only mode and no lint suppression mechanism. The checker
uses the declared stage; it cannot detect stage rollback without trusted history.
Review must reject decrementing the stage or extending expiry merely to pass CI. Removing an
entry requires its replacement/fix in the same change and independent review.
ADRs 0001–0005 have independent M0-only acceptance; it does not extend an expiry.

```json
{
  "version": 1,
  "hacks": [
    {
      "id": "BOOT-4K",
      "what": "Limine-owned mappings may contain block/large-page leaves; only the bootstrap-owned device mapping is explicitly 4KiB.",
      "why": "Initial bootstrap retains the firmware/bootloader address space while validating entry and serial output.",
      "invariants": ["I5", "4KiB-only"],
      "expires": "M1",
      "removal": "Replace and verify all active mappings with exclusively 4KiB leaves BEFORE any allocator, new driver, or SMP work. Do not call the inherited mapping policy compliant.",
      "adr": "adr/0004-bootstrap-memory.md"
    },
    {
      "id": "BOOT-STATIC",
      "what": "One bootstrap CPU owns static ACPI region/metadata buffers and a one-shot device mapping; no runtime lifetime/reclamation model exists.",
      "why": "The initial M0 serial bootstrap is the explicit existing driver exception; allocation, further drivers, scheduling and SMP must not reuse this shortcut.",
      "invariants": ["I3", "I5", "I11"],
      "expires": "M1",
      "removal": "Replace scratch ownership with reviewed memory/lifetime interfaces before allocator, new drivers or SMP; preserve validated ACPI memory until consumers release it.",
      "adr": "adr/0004-bootstrap-memory.md"
    },
    {
      "id": "BOOT-ABORT",
      "what": "Workspace panic=abort and kernel panic halt apply only to bootstrap, not restartable applications.",
      "why": "There is no component runtime, heap ownership, loader or unwind boundary yet.",
      "invariants": ["I3"],
      "expires": "M1",
      "removal": "Scope abort to irrecoverable bootstrap and provide tested component unwind/restart boundaries before introducing runtime components.",
      "adr": "adr/0002-component-model.md"
    },
    {
      "id": "BOOT-UNSAFE",
      "what": "Kernel entry and ACPI FFI need explicitly budgeted unsafe before general non-driver forbid(unsafe_code) enforcement.",
      "why": "Limine request attributes, firmware memory and uACPI callbacks cross boot/FFI boundaries.",
      "invariants": ["I11"],
      "expires": "M1",
      "removal": "Review and isolate trusted boot/FFI modules; apply forbid(unsafe_code) to ordinary native component crates. Keep every remaining trusted boundary explicitly budgeted.",
      "adr": "adr/0004-bootstrap-memory.md"
    }
  ]
}
```

q35 SPCR injection and barebones uACPI are recorded separately in ADR-0003.
They are explicit platform/bootstrap choices, not claims of a complete ACPI
runtime. All shortcuts above block transition to M1 while present.
