# ADR-0005: Board test termination and immutable evidence

Status: ACCEPTED for M0 bootstrap only — see `audits/2026-10-26-bootstrap-final.md`.

The host test runner requires exactly one serial result and the matching board
exit status. ARM additionally requires a QMP guest-shutdown event: process exit
zero after a marker could otherwise be a reset under `-no-reboot`. QMP and JSON
exist only in the host runner. They are QEMU test instrumentation, not an
AluminOS component transport or system API. Guest code uses direct calls and
firmware-described PSCI; x86 test exits are confined to its QEMU board.

Each invocation isolates its image state and retains source/build provenance,
image/config/firmware hashes and serial/lifecycle evidence. This costs build
storage and some redundant compilation. It prevents a concurrent invocation
from replacing an image that another QEMU process is still reading, and lets
a saved log identify the tested bytes. Evidence collection must not treat
missing shutdown events, malformed QMP, timeouts or mismatched hashes as passes.

Host regression suites run before guest tests. Every final matrix includes both
architectures; a green board never compensates for a failed board. `demo` and
`bench` remain errors until implemented. This policy does not claim deterministic
replay support, a desktop, performance parity, or complete OS acceptance.
