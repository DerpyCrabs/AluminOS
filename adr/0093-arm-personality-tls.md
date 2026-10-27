# ADR0093 — ARM owned libc TLS and separate TCB identity

Status: implemented and compile-verified; activation and source review pending.

The ARM/KVM browser port needs variant-I TLS. Reusing x86's raw FS pointer as a
libc TCB would violate the actual pinned ABI. The retained ARM `glue.cpp.o`
descriptor has 144-byte TCB size, alignment 8 and TP_TCB_OFFSET 16. Its accessor
therefore expects TCB = TP − 128. The existing ARM local-exec linker fixture
places its 64-byte-aligned TLS at TP+64, with the next symbol at TP+67.

## Implementation

`arch/aarch64/personality_tls.rs` retains authentic Frames/Pages, calls the genuine
linked placement-construction helper, copies the sole initialized TLS template,
zeros the remaining allocation and retains keys/DTV. Drop quarantines ownership;
only explicit quiescent reclaim releases it. Stack identity, secure canary,
exact final ELF and helper provenance remain unsafe caller obligations.

Given `a = max(p_align, 8)`, choose aligned TP offset round_up(128, a), put the
TCB 128 bytes before it, and put TLS at TP+round_up(16, p_align). Keys follow the
whole TLS memory range, then the two-pointer DTV. This also handles alignments
larger than the TCB prefix without misaligning compiler-generated accesses.
Nonaligned PT_TLS starts, malformed geometry, wrong descriptors and overflow
fail closed. No dynamic TLS or TLS relocation engine is introduced.

Both owners expose `thread_pointer()` for the hardware/scheduler and
`tcb_pointer()` for the upstream object. Cxx/browser publication and runtime
registries now use the latter. Native thread admission authenticates actual
scheduler ID plus actual hardware TP against the retained owner before accepting
its TCB; child scheduling installs raw TP while the C++ trampoline receives TCB.
X86 returns the same address from both methods, preserving its existing ABI.

## Evidence and limits

[Focused evidence](../tests/arm-personality-tls/README.md) includes live extraction
of all 18 fields from the retained ARM object, two layout/geometry tests, actual
production ARM owner construction emitted with a relocation to the genuine
helper, and x86 compilation of the affected shared callers. No replacement
Frames, fabricated helper or fake libc export was used.

The ARM owner adds seven unsafe tokens, matching the existing ownership pattern;
the added x86 getter and shared caller corrections add none. Policy registration
and independent source review remain pending. The current ARM foundation does
not invoke this owner, install its TP or execute libc constructors. Final ARM
ELF/TLS/linker metadata, startup callbacks/relocations, context hooks, entropy,
wall-clock and firmware-authenticated input/network remain integration work.

References: the compiled pin and [runtime ABI](../personality/libc/RUNTIME-ABI.md)
define the libc object contract; [AAELF64 local-exec relocations](https://github.com/ARM-software/abi-aa/blob/main/aaelf64/aaelf64.rst)
define the TP-relative addressing used by the linker. EL1 thread-pointer selection
is the explicit AluminOS toolchain contract, not an assumption of the generic ELF ABI.
