# ARM libc stat regression and cross-architecture ABI probes

All checks ran on Spark1, max eight jobs; no host libc header was used by the
C probes. `evidence/` records exact compiler commands, statuses, source/tool pins
and Rust test output. Source sysroots are the existing pinned native browser
sysroots copied from Spark2, LLVM19.1.1. Rust uses the existing copied
nightly-2026-10-26 toolchain, not an updated toolchain.

Both AArch64 and x86 C probes pass the full assertions/signature inventory in
`personality/libc/runtime/abi/target.c`, including stat, timespec, dirent, errno,
clock, open/fcntl/AT constants, mmap flags and generated runtime export types.
The original probe was x86-specific. The corrected ARM assertions confirm:

* stat size128 align8, mode16, links20 (u32), block-size56 (i32), tail120 (8bytes).
* ARM O_LARGEFILE=0400000, O_DIRECTORY=040000, O_NOFOLLOW=0100000.
* The corresponding x86 flags remain0100000,0200000,0400000, stat size144.

No other discrepancy was found among the probe's asserted fields. This is a
finite ABI inventory, not proof that every unasserted libc type is identical.
The retained check-01 failure also records missing GNU_SOURCE in the initial
probe script; check-02/final root evidence uses the same GNU_SOURCE as actual
target compilation. No declaration was weakened to make it pass.

Two Rust regression tests pass using the **actual runtime-selected ARM Stat**:
full field offsets and a bounded128-byte caller destination with adjacent gap,
canary and surrounding sentinels. The test safely rejects an oversized Stat
before writing, then verifies the real typed write leaves surrounding bytes
untouched and emits the correct ARM field bytes. It matches the failing browser
frame geometry; it does not execute C++ or emulate an actual guest stack.

The complete ARM-host runtime suite also passes: four boundary tests, twelve
core tests and one native contract test. No runtime test changes were needed.
Parent's real ARM browser guest separately established entry success and HTTP;
this focused test directory makes no rendering or guest acceptance claim.

Reproduce after copying the repository inputs into the isolated Spark1 tree:

```
bash tests/arm-libc-stat/check.sh /absolute/fresh-output
cargo test --offline --manifest-path tests/arm-libc-stat/Cargo.toml -j8
cargo test --offline --manifest-path personality/libc/runtime/Cargo.toml -j8
```

Use the pinned remote toolchain PATH and native sysroot locations in check.sh.
