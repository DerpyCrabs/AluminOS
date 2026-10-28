# OS memcpy/memmove length diagnostic

Disabled by `kernel/src/copy_profile.rs::ENABLED=false`. A dedicated source
snapshot sets it true, then the working tree immediately returns to false once
the immutable remote snapshot is compiling. Ordinary builds assemble the exact
existing public aliases without a flag check, wrapper or counters in the path.
Both public APIs share the original overlap-safe scalar leaf.

The ARM wrapper preserves x0..x2 and LR, uses only caller-saved scratch registers
and branches to the original implementation. No TLS, stack, allocation, libc,
clock or recursive callback is used. A static flag gates counting. The exact
lengths0..256 have separate bins; higher lengths use floor(log2(n))+249, so
257..511 maps to257 and the highest uint64 length maps to312. Static AtomicU64
storage is aligned and mapped in the retained image. Relaxed LDXR/STXR updates
avoid lost counts if an interrupt copies while foreground code is interrupted.
The histogram is cumulative and may wrap modulo2^64. Snapshots disable counters
while formatting, avoiding diagnostic recursion; no cross-CPU snapshot guarantee.
Current execution is single-CPU, cooperatively scheduled.

`check.c` validates enabled/disabled counting, exact bin mapping, return value,
whole-arena content and overlapping offsets-33..33 for0..1024 and powers through
64KiB. Built and run only on Spark1 with pinned Clang19, CPU5. Original source
and assembly are compiled together; build log retained in host01/. The diagnostic
browser score includes substantial counting overhead and cannot be used as a
performance result. Use before-Start and final cumulative counters for deltas.
