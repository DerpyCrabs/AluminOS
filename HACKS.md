> SMP scope correction (2026-10-29): the experimental ImageCodec replacement
> is withdrawn. Preserve frozen Ladybird execution semantics; qualify the OS's
> ability to run existing pthreads, not newly introduced browser parallelism.
> ADR0119 and codec-* evidence below are historical, not active acceptance gates.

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
      "id": "X86-SMP-DEFERRED",
      "what": "x86 remains one CPU behind shared topology, affinity and wake interfaces during ARM SMP work",
      "why": "2026-10-28 user scope selects ARM virt/KVM on spark-3; x86 SMP is explicitly out of scope",
      "invariants": ["I12: no x86 SMP or performance acceptance inferred"],
      "expires": "M2",
      "removal": "Implement and guest-verify x86 SMP before advancing past the M1 foundation",
      "adr": "adr/0115-arm-smp-scheduler.md"
    }
  ]
}
```

q35 SPCR injection and barebones uACPI remain explicit platform/bootstrap choices
in ADR-0003, not claims of a complete ACPI runtime. BOOT-ABORT retirement is
approved in [the component acceptance audit](audits/2026-10-26-component-unwind-acceptance.md):
both targets unwind owned filesystem state, reclaim allocations and restart twice;
recursive cleanup panic terminates explicitly. General loaders, SMP and leaked
resource reclamation remain separate obligations. No whole-M1 acceptance,
performance, desktop or browser completion follows from these
retirements. New trusted authority requires review and exact unsafe budgets;
ordinary native component crates must forbid unsafe code.
