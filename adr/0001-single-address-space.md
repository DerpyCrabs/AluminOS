# ADR-0001: Native components share an address space and privilege level

Status: ACCEPTED for M0 bootstrap only — see `audits/2026-10-26-bootstrap-final.md`.

Use Rust native components in one address space and one privilege level. Native
service calls are typed function calls with ownership transfer, not syscalls,
serialized IPC, a message bus or POSIX descriptors. POSIX belongs exclusively to
a compatibility personality for ported software (including Ladybird's C++ code).

This avoids routine address-space switches and enables owned data exchange, but
provides no hardware fault/security isolation between native components. Rust
and audited unsafe boundaries are essential; arbitrary memory corruption cannot
be promised recoverable. Linux guests and EPT are future separate work.

Only the bootstrap image exists today. No component-call latency, zero-copy or
restart guarantee has been measured. Acceptance needs runtime interface review,
ownership tests and benchmarks; a grep check cannot establish these properties.
