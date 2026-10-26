# ADR-0002: Typed, owned, restartable native components

Status: ACCEPTED for M0 bootstrap only — see `audits/2026-10-26-bootstrap-final.md`.

Components will be crates with typed interfaces, explicit ownership and lifetimes,
component-owned heaps and an exchange mechanism. Services such as IME, clipboard
and session will be directly called components. Device traits hide implementations.
POSIX adapters translate foreign application conventions at the personality edge;
native kernel/UI/system APIs must not expose errno, fd or ioctl.

Restart requires unwind boundaries, cleanup of outstanding resources, recovered
service state and kill/restart tests. Rust types alone do not supply these.
Current panic=abort and panic-to-halt are bootstrap behavior only, recorded as
BOOT-ABORT; extending them to apps would violate I3. No runtime components,
component heaps, scheduler, interrupt/timer/SMP interfaces or restart tests exist.

Tradeoff: direct sharing removes protocol overhead but couples interface and
resource lifetime evolution. Before M1 runtime work, review how ownership survives
consumer failure and how retained references are revoked without dangling access.
