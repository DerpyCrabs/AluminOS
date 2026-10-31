# ADR0134: x86 native scalar memcpy

Status: implemented; native host correctness and one private guest interaction verified.

Small native raster copies reached compiler-builtins' general REP setup even for
16-byte transfers. Native x86 C++ profiles now provide the standard `memcpy` ABI
with scalar paths for 0, 1–3, 4–7, 8–16, 17–32 and 33–64 bytes. Larger copies
align the destination with at most seven byte copies, then use REP MOVSQ and a
REP MOVSB tail. The original destination is returned. `memmove` is unchanged.

The caller supplies live, disjoint readable/writable ordinary RAM extents and
the SysV DF=0 entry condition. Every load/store stays inside the requested
extent, including first/tail accesses. The implementation changes only SysV
caller-saved GPRs and arithmetic flags. It uses no SIMD/x87/AVX, stack storage,
TLS, allocation or privileged state; IRQ entry requires no additional state.

`arch/x86_64/memory_ops.rs` has an exact unsafe budget of one for its C ABI
declaration. Its reviewed assembly body is `arch/x86_64/copy.S`. A strong
`memcpy` alias resolves to the same entry in native x86 C++ builds. The pinned
nightly x86_64-unknown-none compiler-builtins archive exports weak `memcpy`;
the final guest link must still attest alias identity and the actual call path.
The target guard lives inside the architecture module; ARM sources are unchanged.

Run `python3 tests/x86-platform/test_memcpy.py -v` on native x86_64 Linux.
The host executable links the exact assembly under `aluminos_x86_memcpy`, without
overriding host libc. It covers 264,482 guarded/sentinel cases: lengths 0–256,
all source/destination alignments 0–31, exact leading/trailing guard boundaries,
and bulk lengths from 1 KiB through 1 MiB. Read-only source pages also reject
source writes. Another 268 calls check callee-saved GPRs, destination return and
DF=0. Null pointers with zero length are covered. Generated binaries, command
records, diagnostics and results remain under ignored
`target/desktop-click-fix/x86-memcpy/`.

The frozen `image-fast-copy` guest resolves both symbols to `0xffffffff80001910`;
its assembly and embedding sources match the working source hashes. A private
GTK/XTest run at 3794×2053 exercised the existing port3001 server, populated
directory rows and a real launcher click after 1,461 guest motion reports.
Physical press to the first popup scanout was 416.502ms, without sampling pauses.
This remains perceptibly slow and does not qualify the unreproduced desktop
ignored-click failure. A VM freeze has not been established. Raw input, source,
scanout and cleanup proof is retained under
`target/early4k-repro/run05-fast-copy/`.
