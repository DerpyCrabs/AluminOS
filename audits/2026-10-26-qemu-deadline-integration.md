# TCG deadline platform integration evidence

Parent runtime record; independent integration acceptance remains pending.
The host implementation has conditional source approval in
[the separate review](2026-10-26-qemu-deadline.md).

The existing x86 OVMF/AluminOS suite passes **all ten expected outcomes** with
the reviewed emulator, including memory protection, component unwind/fatal
cleanup, physical frame reuse and actual framebuffer capture. This proves
compatibility of the changed emulated CPU and firmware fixture; AluminOS has
not yet activated its own TSC-deadline interrupt backend.

- Runner: spark-2, `/home/crab/Projects/AluminOS-runs/qemu-harness-01`.
- Command: `cargo +nightly-2026-10-26 xtask test --target x86_64 --timeout 120`.
- Result: exit 0; host checks and source policy pass.
- Invocation: `target/xtask/logs/run-1793024351217630828-2734518`.
- Local evidence: `target/remote-evidence/spark-2/qemu-harness-01/`.
- Display: `x86_64-display-1793024481407958392-2734518`.
- PPM SHA256: `e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`,
  identical to the previously inspected and accepted framebuffer image.

The harness copies the private executable, verifies the final approved SHA256
`655a63746d92c64a1881969bdcc0ad87e59e8018af6310fda091664ab339389f`, removes
write permission and launches that exact copy. It snapshots the complete
`pc-bios` resource directory using the existing tested immutable-source helper,
verifies the resulting manifest SHA256
`ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`, and passes
the frozen directory with `-L`. Each guest retains hashes, manifest, command,
version, firmware, source and result records. Binary and ROM copies remain on
the runner; local evidence omits those large copies.

Default installation is `$HOME/qemu-tsc-deadline`; `QEMU_DEADLINE_ROOT` changes
only its location, never either hash pin. There is no PATH fallback for x86.
ARM command generation and its KVM binary remain unchanged. The command test
failed first against the old CPU options (`deadline-red.log`), then passed
with the exact opt-in/frequency/enforce options (`deadline-green.log`).

This snapshot intentionally precedes concurrent architecture mapping work.
Later mapping/interrupt implementations need their own runtime evidence.
Unmodified Linux's actual lapic-deadline selection and sleep/interrupt evidence
use the same final emulator hash and are recorded in the host package proof;
neither these results nor the guest regressions are a performance comparison.
