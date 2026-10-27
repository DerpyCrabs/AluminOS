# ARM KVM entropy provider

`arch/aarch64/entropy.rs` implements the existing architecture API
`fill(&mut [u8]) -> Result<(), Error>` using real SMCCC TRNG HVC calls.
There is one unsafe block, the documented HVC assembly boundary. No module
inclusion, unsafe registration or kernel behavior is changed by this handoff.

The platform must execute at EL1 under a trusted KVM hypervisor exposing the
HVC conduit (the current QEMU virt `secure=off,virtualization=off` arrangement).
KVM's TRNG feature bitmap/filter must permit the calls. This does not detect a
missing HVC conduit safely on arbitrary machines; native firmware/EL2 use needs
its own authenticated conduit selection. Linux KVM supplies host random bytes;
SMCCC availability does not establish host honesty or independent physical RNG
provenance. No RNDR instruction, timing seed, PRNG or fallback is used.

The provider checks TRNG version major 1, then FEATURES support for VERSION,
FEATURES and RND64. Discovery uses low 32 bits according to SMC32. Each RND64
request asks for 64 bits; successful entropy is taken from x3, not x1. Only
NO_ENTROPY (-3 as a 64-bit return) is retried, at most ten calls per word. Other
sampling errors fail immediately. Any failure clears the complete destination,
including bytes filled earlier. Empty requests do not invoke HVC. Output is
never logged. The assembly explicitly supplies x0..x7, captures x0..x3 and
conservatively declares C caller-clobbered registers with `clobber_abi("C")`;
callee-saved registers/SP rely on the SMCCC hypervisor contract. It claims no
memory/flag preservation or purity.

Primary implementation/ABI sources are retained in `evidence/sources/`, pinned
by `sources.sha256`. These are Linux **v6.12**, not a floating master snapshot:

* [KVM TRNG](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/kvm/trng.c)
  defines status values, version 1.0, supported functions and x3 ordering.
* [KVM hypercalls](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/kvm/hypercalls.c)
  routes TRNG IDs and shows feature filtering.
* [SMCCC header](https://github.com/torvalds/linux/blob/v6.12/include/linux/arm-smccc.h)
  supplies DEN0098 function IDs and call wrappers.
* [SMCCC assembly](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/kernel/smccc-call.S)
  supplies the HVC conduit and x0..x3 return convention.

Verification ran only on Spark1, serially, with the existing pinned toolchain
copied read-only from Spark3: nightly-2026-10-26, rustc
`1.101.0-nightly (76456a688 2026-10-25)`. No toolchain installation or update.
Five protocol tests pass: empty requests; rejected discovery; x3/partial-word
consumption with transient retry; exhaustion after a successful earlier word;
and immediate failure on permanent/invalid status. The injected protocol
responses exist only in tests; they provide no runtime entropy implementation
and do not execute HVC. Real guest invocation remains parent verification.

The no_std `compile.rs` wrapper includes the actual production module and
compiles for `aarch64-unknown-none`; object and disassembly are retained. A first
direct module compile omitted crate-level no_std and was corrected by this
wrapper. Host protocol tests do not call the privileged production `fill`.

Spark1 reproduction, from `~/Projects/AluminOS-arm-entropy`:

```
toolchain/bin/rustc --edition=2024 --test source/arch/aarch64/entropy.rs -o protocol-tests
./protocol-tests
toolchain/bin/rustc --edition=2024 --crate-type lib --target aarch64-unknown-none --emit=obj source/tests/arm-entropy/compile.rs -o entropy.o
```

`evidence/artifacts.sha256` pins the compiled inputs/object. Parent owns module
inclusion, unsafe-budget registration and actual KVM guest smoke/network use.
