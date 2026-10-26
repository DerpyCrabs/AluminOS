# Finite x86 memory probes

Implementation against `audits/2026-10-26-negative-memory-design.md` and the
parent's common records/store injector. This is implementation/assembly evidence,
not guest acceptance. No QEMU was run by this worker.

The public architecture entry points are `unsafe reject_before_activation` and
safe `run_after_activation(&mut Active, PostCase)`. Evidence constructors and
fields remain private. Both entry points enforce the image's selected case.
There is no safe arbitrary address, resume PC, callback or IDT modification API.

Pre cases reuse production `memory::prepare`, including cache/control validation,
resource coverage, encoder setup and arena acquisition. The parent-owned
`probe_store::reject` consumes the genuine inactive Store, imposes exact
one-page-short capacity or writes raw descriptor 2 after build/before verify.
Only scalar rejection evidence returns. CR0/CR3/CR4/EFER snapshots bracket the
operation; root1 is unused zero. There is no activation call in this path.

Post cases require the retained Active owner and a fresh actual-CR3 tree walk.
The preparation checks RX probe text, R rodata, RW data, and absence of
0x20000000 in the manifest. Fixed assembly performs byte writes to text/rodata,
an indirect call to a data byte, or a read at 0x20000000. The data byte is RET:
if NX fails to fault, the operation returns NoFault instead of running arbitrary
bytes. Writes preserve the existing RET byte even if protection is broken.

Installed owns a one-shot flag. It copies the permanent IDT to the retained
stack and replaces only vector 14; NMI/MC/DF retain their existing fatal IST
gates. No permanent IDT backing is modified. The PF handler checks the exact
fixed PC and first-fault condition, records CR2 and the complete error code,
and resumes only its internal recovery label. Rust validates exact PC/address,
count=1, vector 14 by exclusive gate routing, and full-width status 3/3/17/0.
The mask is 0xffffffffffffffff. Other vectors, an off-site PF or another PF are
fatal failures, never success or timeout-as-proof. A recoverable mismatched
status/address returns UnexpectedFault after restoration.

The temporary IDT is removed and saved CR2 restored before evidence validation;
IDTR/selectors/IF and CR2 are read back. CR0/CR3/CR4/EFER must equal their saved
values. Finally a new actual CR3 sample is checked against the owner and walked
with production inspect_roots. No cached inspection report establishes success.

## Unsafe ceiling and assembly review

Exactly six new Rust unsafe blocks: three in memory_probe.rs (fixed control
reads, production arena take, assembly invocation), three in faults.rs (private
IDT copy, temporary IDT/CR2 transaction and fixed execute call, CR2 readback).
Two new unsafe functions (public pre entry, internal finite execute); one new
unsafe extern block; one global_asm block. No new unsafe impl. Existing takeover
unsafe sites are retained, including the stack sample relocated into preparation.
No shared policy/common-module unsafe is added by this worker.

The ceiling assumes the existing sole bootstrap CPU, CPL0, IF=0, no concurrent
control/resource mutation, authentic permanently reserved image, retained live
stack, CET disabled and installed owned descriptors. The temporary 4096-byte IDT
and PF frame consume that retained stack. Unexpected faults can terminate the
image; this API is not a general fault-recovery service.

Reviewed final spark-2 disassembly: R12/R13 saved/restored, 8-byte padding ensures
16-byte alignment before CALL, no Rust calls in the handler. After pushing RAX,
PF error is at RSP+8 and RIP at RSP+16. Handler removes its saved RAX and error
word before IRETQ. Execute recovery removes the unconsumed CALL return address;
normal no-fault RET removes it itself. Both routes then remove padding and
restore callee-saved registers. Handler fatal branches resolve to the existing
fatal entry (same address as the zero-size probe-end marker).

## Focused verification (2026-10-26)

All execution occurred only in spark-2:/tmp/aluminos-x86-probes-20261026.
Initial focused host test was red because memory_probe.rs did not yet exist;
after implementation `finite_probe_rejects_wrong_frame_and_extra_status_bits`
passed (one test). It exercises all four statuses, wrong vector/PC/address,
high unexpected status bits, zero faults and repeated faults.

Release x86_64-unknown-none builds passed for write-text, then final-source
execute-data and capacity, and featureless after the shared preparation
refactor. No exhaustive feature matrix, repeated passing predicate test, guest
boot, commit or ledger change was performed. Final-source assembly was reviewed
from `disassembly.txt` in that isolated directory. Remaining compile warnings
in probe images: unused evidence type reexports and parent main's unreachable
post-exit statement. Featureless build was warning-free.

Final local and isolated source SHA256 values matched:

```
0852ef1d4b4ea0ba8a85bb937181ddec0d212635eb29cdc8d707566a81512191 memory_probe.rs
bd260abf0f309067c66e9d34aa2ed7e5f11d7e35d53d97b49b916028b6009bc8 memory.rs
17d893987b6cd382614a4e2b132d13bb1f608076fa924bdc0b9e70f3870605b4 faults.rs
95e9aa7656899dcb52b2b1c063931ba2e0efd01086d32a9e7d11659ad0a8057c host_tests.rs
```

Parent owns aggregate guest acceptance and module wiring. No claim that a guest
fault actually occurred is made from host tests or compilation.
