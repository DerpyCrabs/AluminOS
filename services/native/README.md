# Native service contracts

`aluminos-native-services` is a dependency-free `no_std` contract crate. Native
backends implement these typed Rust interfaces; the libc personality consumes
them. It contains no POSIX ABI, descriptor table, errno conversion, hardware
access, allocator, implementation backend or implicit authority provider.

The existing interface moved unchanged from the libc runtime. The compatibility
path `aluminos_libc_native_runtime::native` re-exports these exact types and traits.
There are no wrapper types or duplicate trait implementations. In particular,
lease ownership, IRQ masking, quiescence, failure quarantine and nonpanic
requirements are unchanged. Numeric IDs alone do not supply a resource owner.

Three unsafe traits (`PageLease`, `MappingLease`, `NativeServices`) express the
existing trusted implementor contracts. The fourth unsafe site implements the
mapping trait for an uninhabited type; it cannot construct mapping authority.
There are no unsafe operations or architecture branches in this crate.

This extraction fixes contract ownership, not the entire image composition
boundary. The final kernel image still links personality implementations and
contains adapter wiring. See [ADR0084](../../adr/0084-native-service-contract.md)
and the [focused evidence](../../tests/native-contract/README.md).
