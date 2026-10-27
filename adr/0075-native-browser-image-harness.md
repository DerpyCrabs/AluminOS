# ADR0075: Explicit native browser image and frozen provisioning

Status: accepted for image construction; browser acceptance remains unavailable.

## Decision

`--target x86_64 --case browser` selects a distinct `ImageCase::Browser` and
`test-browser` kernel feature. It never aliases `cxx` or changes the Cxx case.
Browser uses the existing network launch-v3 CPU, reviewed no-network OVMF,
pinned patched QEMU, HTTPS modules and prelaunch clock-window contract, plus
1024x768x32 display. The current network QEMU executable pin is unchanged
(`6ad09891...` in `xtask/dependencies.txt`). Other architectures and implicit
`all` selection are rejected for this explicit case by both command entrypoints.

Before compiling the image, invoke the frozen source's
`toolchains/cxx/browser-inputs.py <invocation>/browser-inputs`. Its reviewed
output contains the 76 real Ladybird archives, allocator bridge and
`resources.tar`; no small C++ entry or synthetic archive substitutes for them.
Cargo receives `ALUMINOS_BROWSER_INPUTS=<invocation>/browser-inputs`. The actual
linked kernel is retained read-only as `browser-kernel.elf`, with
`browser-kernel.sha256`; existing build command and source provenance apply.

The only resource module origin is that invocation's provisioned
`browser-inputs/resources.tar`. Require a regular read-only input, authenticate
it against the reviewed `browser-inputs.lock.json` hash before and after copying,
and make the copy read-only. Limine exposes it as `/browser-resources.tar` with
marker `aluminos-browser-resources-v1`. Include it in the closed FAT inventory
and image hash; check the pinned resource hash again before launch. There is no
caller-selected resource path or fallback. Kernel authentication and retention
of these same immutable bytes is owned by ADR0076.

Browser acceptance has a separate branch returning the explicit error
`browser-specific verifier unavailable`. Neither CXX serial acceptance nor the
existing two-panel display classifier can make it pass. The existing display
capture transport may collect diagnostics, but does not establish browser
rendering or input correctness. The parent implementation must replace this
gate with genuine rendered/browser/input evidence. Browser is intentionally
absent from `ImageCase::ALL` while that verifier is unavailable, so old default
matrices keep their existing behavior; explicit selection still builds it.

## Validation

Focused Python tests first failed on missing browser environment and selection
wiring on isolated Spark2. Native host Rust tests then verified exact module
configuration relative to Cxx, identical network QEMU arguments, unavailable
acceptance, rejection of missing/tampered resources and byte-preserving,
read-only copying of the real frozen provisioner resource. Remote forwarding
and old launch/network/host regression tests also passed. Evidence and precise
commands are in `tests/browser-harness/`. No kernel build, QEMU or guest run was
performed for this harness change; these tests do not claim a native browser
boot or acceptance.
