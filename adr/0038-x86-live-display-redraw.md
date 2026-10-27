# ADR0038: Scoped x86 display redraw after Host handoff

Status: implemented for x86 only; Host integration proposed as a patch, not applied
in this checkout. Host tests and freestanding compilation/link retention verified
on Spark3. No new guest or interactive display acceptance is claimed.

## Context and decision

The initial desktop obtains `Active::claim_display()` and drops its `BootDisplay`
before `BootstrapHost` permanently retains `&'static mut Active`. The one-shot
external handle cannot be claimed again. The display resource and inspected table
owner nevertheless remain inside Active.

Add this safe owner operation in `arch/x86_64/memory.rs`:

```rust
pub fn present_display(&mut self, frame: &aluminos_scene::Frame) -> Result<(), Error>
```

Both paths use private `borrow_display`, which rejects a missing actual table
owner (`_tables: None`, the publication poison state) and a missing retained
display resource before entering the existing unsafe constructor boundary.
`claim_display` preserves its poison-first check, one-shot external admission,
and failure behavior. Scoped presentation neither consumes nor resets that
admission bit, so it works before the external claim and repeatedly after its
handle ends. It returns only `Result`, never a writer or framebuffer reference.

The exclusive `&mut Active` borrow excludes both an outstanding external writer
and mapping publication. There is no new framebuffer mapping, clone of the owner,
or raw-pointer authority. Copying the existing numeric Resource still grants no
write authority. Takeover's actual-root/PAT/MTRR proof and its control stability,
sole-CPU and retention obligations remain unchanged. Poison checks use the actual
retained `VerifiedTables` option, not the historical inspection report. The
existing pixel validation, volatile stores and `SFENCE` complete presentation.

Presentation errors become `Error::Input("display presentation failed")`; owner
errors retain their existing messages. An initially attempted Display error
variant was removed after the x86 build exposed exhaustive consumers elsewhere;
the final patch does not widen the memory error enum or edit those consumers.
The private constructor's safety documentation now describes exclusive borrowing
rather than requiring the lifetime-global one-shot external admission condition.
Unsafe token counts remain exactly **14 in x86 memory, 3 in x86 display**, with
zero added sites or increased budgets.

## Proposed Host integration

`tests/live-display/host-present-frame.patch` adds exactly this safe method to
`BootstrapHost` (x86 cfg only):

```rust
pub fn present_frame(
    &self,
    frame: &aluminos_scene::Frame,
) -> core::result::Result<(), crate::arch::memory::Error> {
    self.with(|s| s.active.present_display(frame))
}
```

It uses existing Host admission and poison handling, keeps State borrowed until
publication completes, and introduces no allocation, rendering or callbacks.
The caller owns the Frame and guards any heap allocation separately. Existing
Host `with` rejects reentrancy and poisoned Host state by its existing fatal
policy; this method does not change that policy to a recoverable Result.
The patch was applied only to the disposable compilation copy, not to the
parent-owned Host source here.

## Focused evidence, 2026-10-26

Runner: `spark-3` (`spark-acb5`), isolated checkout
`/tmp/AluminOS-live-display-0038`. Every Cargo invocation used `-j 8` and
`CARGO_BUILD_JOBS=8`. No local build, Spark1, ARM target build/modification,
QEMU/guest, delegation, or commit was used.

Evidence is retained under `tests/live-display/evidence/` here, with complete
symbols and disassembly additionally retained at that path on Spark3.

- **1 expected missing-API red compilation** against the pre-change memory
  methods: `red-api.log`, E0599 for `present_display`. An initial fixture path
  setup error was corrected before this meaningful red result.
- **5 passing host tests**, zero failed/ignored/filtered: `green-api.log`.
  Repeated redraw after external claim and unchanged padding; scoped presentation
  before claim without consuming it; absent resource; poisoned owner after
  claim; invalid frame without stores followed by successful recovery.
- **2 expected borrow-check compilation failures**, both E0499:
  `external-borrow.log` rejects presentation while a subsequently used external
  writer remains borrowed; `second-claim.log` rejects two simultaneous claims.
  These concern unchanged borrow signatures/bodies from the first green; only
  error mapping subsequently changed. The five behavioral tests were rerun for
  that relevant change; passing borrow checks were not repeated.
- **1 successful x86 freestanding kernel build/link** after the error correction:
  `x86-build.log`, `x86-elf.log`. A fixture-only named wrapper plus linker
  `--undefined=fixture_present_frame` roots the proposed Host call. Retained
  disassembly in `x86-retained-bodies.log` shows Host admission, its closure's
  `Active::present_display` call, `borrow_display` checking the concrete
  `Option<VerifiedTables<Store, Format, 512, 512>>`, construction, the writer,
  and `SFENCE`. This is compiled production code, not unused API typechecking.
  The initial symbol assertion assumed old Rust demangler punctuation; inspection
  corrected that assertion without rebuilding or rerunning passing tests.

The host fixture inserts the production claim/present/borrow methods verbatim
into a minimal Active shell with `Option<()>` standing in for table ownership.
It compiles the production display writer against real Frame/display/memory
crates, substituting only a compiler fence for x86 SFENCE on the Spark's host
CPU, and writes to fixture-owned memory. These tests establish API state,
borrowing and pixel behavior, **not takeover/cache hardware correctness**. The
full x86 build separately compiles the real Active, table ownership, untouched
hardware writer and proposed Host integration. It is not runtime execution.

Production source and linked ELF hashes are in `inventory.log`. The ELF SHA-256
is `ba3280c2e5df51e8cadf73134176ccae281f8e95e361e1b3113e0df336bd0a6a`.
To reproduce in a fresh isolated Spark2/3 snapshot, place pre-change memory.rs at
`tests/live-display/before-memory.rs` and run
`python3 tests/live-display/verify-spark.py`. The script mutates only that disposable
snapshot (Host patch, root wrapper and generated host fixture); do not run it in
the working checkout. The saved before file and generated/build outputs are not
part of the proposed source diff.

## Limits and follow-up

Prior display source/final audits establish the closest working ownership and
cache path; this change reuses that path without claiming their runtime evidence
covers new integration. Parent input/window source review is reported passed.
Device BME handoff remains unresolved and is not addressed by this API. The
parent owns Host integration and the eventual input/drag scanout harness. There
is no claim of runtime UI, drag, or interactive display acceptance here.
