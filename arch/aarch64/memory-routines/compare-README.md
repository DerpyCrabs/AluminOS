# ARM standard memory comparison candidate

Pinned ARM-software/optimized-routines commit
f5205d212ac67727689176b7fcfaef7864d898a5, string/aarch64/memcmp.S, offered MIT
license (upstream/LICENSE retained). Original source is unmodified. Spark1
Clang19.1.1 mechanically preprocesses it with the private symbol rename and
WANT_GNU_PROPERTY=0. Generated `.L` labels are namespaced `.Lmemcmp_` because
Rust combines global_asm blocks; without this, the first guest build collided
with an existing copy routine label. Exact inputs, command and hashes are in
compare-provenance.json; compiler SHA256 is
4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1.

Requires ARMv8-A ASIMD and unaligned accessible Normal RAM, already admitted for
production fill before Rust execution. Uses only caller-saved X0..X8/V0..V5,
condition flags, no stack, sysregs, allocation or device memory. Both operands
must provide n readable bytes; they may alias; zero length reads no bytes.
Return sign follows unsigned first-different-byte ordering, not an exact magnitude.
The routine is not constant-time and is not a cryptographic comparison API.

Private candidate is linked independently of production memcmp. The focused
memory-compare case verifies standard semantics on owned guarded guest mappings,
all 0..256 lengths plus larger boundaries, independent alignments, both unsigned
signs, aliases, guard edges and every first-difference position at scalar/SIMD
thresholds. Timing uses actual opaque indirect calls, warmup3/measured11 and
min(4096,1MiB/n) repetitions, excluding setup/checks/logging. Fresh run.AdBImEvl
passed. Primitive gains are not a browser score claim. Production integration
will use the libc interface and require final symbol readback.
