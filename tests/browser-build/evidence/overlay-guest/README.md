X86 browser startup with both bounded lookup optimizations, Spark2, 2026-10-27.

Remote `/tmp/aluminos-browser-overlay.wHMUegLM`, invocation
`run-1793057018064433798-787528`, guest
`x86_64-browser-1793057020177493307-787528`.
ELF `06c561ee9b972a87c58d31a85ee30519ec4c432b1a58e24329512cdf463ff696`.
Exact kernel source, manifest, build/layout logs and ELF:
`/tmp/aluminos-browser-callbacks.pJkFOnEr/overlay-proof/`.
Guest source-manifest describes the diagnostic host harness, NOT a kernel
rebuilt from that harness snapshot. Inputs and closed boot-image hashes remain
retained separately. All earlier failure runs remain unchanged.

Observed real entry result 0, event-pump entry, and host authenticated HTTPS
GET /browser with nonce `51a6fcd1974cc786ee949870864b24e7`, response 200.
No fabricated browser marker or successful acceptance verdict. The timed
210-second QMP screenshot remains the old two-panel bootstrap scene. The run
expires at 240 seconds; layout/paint and browser input remain unverified.
The PNG is a lossless conversion of this actual PPM and was visually inspected.

Next diagnostic should sample registers AFTER response delivery and inspect
paint/presentation, not repeat constructor/ABI suites. Existing samples stop
at 165 seconds, before the late request/pump transition; do not use them to
claim the later paint path is stuck in the same loop. Keep the 300-second
clock-fixture boundary. The system-Interaction C++ derivative is now separately
compiled; its archive selection and Rust six-export bridge remain unintegrated.

Private VARS/key and duplicate QEMU/ROM/CODE binaries are omitted from local
copy. Exact runner artifacts and their hashes are retained.
