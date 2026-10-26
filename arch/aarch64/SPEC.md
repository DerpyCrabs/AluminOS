# Owned EL1 stage-1 descriptor subset

`paging::Format::new(Snapshot)` validates supplied numbers only. It does not
establish EL1, non-secure execution, virtualization state, CPU features or live
register values. Its private fields freeze geometry and selected attributes.
It cannot authorize activation. Levels 0..2 contain tables; level 3 contains
4 KiB pages. Only raw zero represents an absent entry in this owned format.

The baseline is two complete 48-bit VA regions (upper 16 bits all zero or all
one), with 32/36/40/42/44/48-bit PA. TCR must equal `0xb5103510 | IPS<<32`:
48-bit halves, 4 KiB, WBWA inner-shareable walks; other bits zero. This excludes
TBI, HA/HD, HPD, LPA2 and descriptor extensions. SCTLR.M must be set; WXN and
both endian controls must be clear. Other SCTLR fields are not certified.

Pages use AF=1, SH=3, UXN=1, supervisor AP and PXN from requested permissions.
The decoder permits AP user bits for semantic inspection, applies APTable
restrictions to writable/user access and PXNTable to privileged execution.
UXNTable cannot further restrict the already mandatory UXN=1. NS/NSTable,
DBM, contiguous hints, nG, software bits and unowned bits fail closed, as do
all blocks. Hardware AF/dirty changes are disabled: AF must stay set and no
other descriptor mutations are tolerated as hardware updates.

Primary references:

- [Arm Address Translation guide 100940_0101, §§4.2–4.5](https://documentation-service.arm.com/static/5efa1d23dbdee951c1ccdec5):
  four-level format, AP/SH/AF and PXN/UXN fields, hierarchical restrictions.
- [Arm Cortex-A55 TRM 100442_0200, §B2.97](https://documentation-service.arm.com/static/5e7e09f6a3736a0d2e862d2f):
  TCR field layout and HA/HD controls. The implementation targets the baseline
  format, not an assertion that the current CPU is an A55.
- [Arm architecture manual DDI0406C.c, §B3.7, table B3-7](https://documentation-service.arm.com/static/5f8daeb7f86e16515cdb8c4e):
  long-descriptor APTable encoding: bit 61 forbids unprivileged access, bit 62
  forbids writes. The same hierarchical restriction is used in this baseline.
- [Arm DDI0600A.c, §G1.3.12](https://documentation-service.arm.com/static/5fad544dca04df4095c1c90c):
  MAIR_EL1 slot encodings shared with VMSAv8-64. Selected Normal slot must be
  `ff` (inner/outer WB non-transient read/write allocate); Device must be `00`
  (nGnRnE). No register rewrite or guessed boot slot is performed.

The trusted activation layer still owes complete CPU/control-state validation,
including extensions outside these snapshots, storage identity, barriers,
both-root transition and invalidation.


## Owned boot framebuffer

`Format::new_with_framebuffer` additionally accepts inherited MAIR slot 1 only
when its byte is `ff` (Normal WB) or `44` (Normal NC), distinct from Normal slot
0 and UART slot 2. Slot 1 is never rewritten. Encode/decode preserve a distinct
`BootFramebuffer` kind, Inner Shareable, UXN/PXN; executable framebuffer leaves
fail even if an ancestor would mask execution. Existing snapshot literals and
no-display constructors remain unchanged.

`memory::takeover_display` adds an authentic exclusive framebuffer obligation
to `takeover`'s existing contract. Its exact RW/NX page mapping must occur once
in the bounded manifest, with no other framebuffer mapping or resource alias.
The final high root alone contains scanout; temporary roots remain unchanged.
The owner retains both table sets and inspects actual TTBR roots before lending
its one-shot mutable `BootDisplay` borrow. Copied metadata confers no writes.

Presentation uses checked word conversion, aligned volatile stores to visible
pixels only, and no scanout reads. MAIR1 WB requires `DC CVAC` for the envelope
rounded using `CTR_EL0.DminLine` (`4 << field`); numeric preflight proves every
line lies within the owned page envelope. `DSB SY` completes cleans before
return. NC requires only `DSB SY`. Register/cache maintenance must be nontrapping,
controls stable, and the sole CPU/exclusive-reservation contract persists while
the handle exists. Publication is not vblank synchronization. No table or
manifest capacity increase is made.

Loader/cache provenance: ADR-0011's pinned-source correction; Arm DC CVAC cleans
to PoC, rather than merely ordering WB writes with a barrier.
