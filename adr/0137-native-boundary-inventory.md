# Native boundary inventory after the current-engine replacement

The architecture policy now covers the existing GPU/Mesa and current Rust
platform sources, including qualification code. The exact per-file ceilings in
`unsafe_budget.toml` describe the source at this change; they add no reserve and
do not certify the correctness of arbitrary future code below a ceiling.
Architecture dispatch, dependencies, unregistered sources and stale entries
remain separately checked. Counting rules are unchanged, including unsafe
function types, exported attributes and test code.

The reviewed boundary categories are:

- Scheduler homes authenticate a permanent scheduler on its own CPU. Remote
  clients carry spawn targets; they cannot borrow remote scheduler state.
  Added test blocks exercise cross-CPU publication and foreign-owner rejection.
- Executor nanosecond deadlines retain the existing affine capture contract:
  callbacks run and are destroyed on the fixed owner, with cancellation and
  quit draining. Browser exports forward that same contract, without invoking
  foreign callbacks under native locks.
- Mesa callback tables borrow the retained display synchronously. Handles,
  mapped ranges and submission serials remain validated by the native owner;
  C command/image producers must retain their resources until GPU retirement.
  Scene teardown releases the C session before its boxed device; failed GPU
  teardown quarantines DMA resources instead of reclaiming them prematurely.
- GR/CE/NVDEC ring writes require exclusive ownership of retained backing.
  Fence and GET observations precede reuse; memory reclamation requires the
  existing teardown/reset receipt. Diagnostic readbacks are outside ordinary
  rendering and cannot substitute for completion fences.
- The Rust platform uses the current personality's allocator, TLS, thread,
  futex, clock, entropy and byte-stream ABI. Allocator ownership pairs with the
  same free operation; thread entry takes its Box once; joins/detaches consume
  the handle. Buffers are borrowed for synchronous calls and I/O lengths are
  checked before being returned to Rust callers.
- NAK panic handling uses a synchronous callback and preserves Rust cleanup;
  the native guard rejects masked or nested compilation. Host-only exporters
  and boundary tests have separate file budgets. Ext4 ABI qualification owns
  its allocation header, startup vectors and test buffers for each C call.

The inventory includes previously introduced behavior, not additional unsafe
operations in this patch. The executable checks are `scripts/remote.sh
arch-check --target x86_64` and `scripts/remote.sh host-test --target x86_64
--case nvidia`, plus existing scheduler/executor/platform regression suites.
Raw results remain in ignored `target/remote-evidence/` and
`target/ext4-preflight/`. Review must examine ownership and failure paths;
passing keyword counts alone is not a safety proof.

Verification: `mind/run.5U9pdl99` passed the full NVIDIA host suite, including
platform ownership, compositor lifecycle, the current Mesa host generators,
NAK and native compiler adaptation tests. `mind/run.PgMeYkB4` passed arch-check
and the native contract check. These are host results, not a new GPU VM run.

Independent final read-only review found no blocking defect in this diff or
the inspected scheduler/executor/GPU ownership contracts. Its scope was the
inventory and cache changes plus key boundary paths, not a line-by-line proof
of every GPU/FFI operation. The combined platform suite ran 367 tests with one
existing ignored test and no filter; the consolidation removes no coverage.
