# ADR0051: Bounded x86 RDRAND entropy boundary

Status: source implemented; pure host tests and freestanding x86 link checked;
parent integration and guest verification pending.
Date: 2026-10-26.

## Decision and frozen API

`arch/x86_64/entropy.rs` provides the safe x86-only API:

```rust
pub fn fill(output: &mut [u8]) -> Result<(), Error>;
pub enum Error { Unsupported, Unavailable }
```

Empty requests succeed without probing. Nonempty requests check the maximum
basic CPUID leaf and leaf 1 ECX bit 30 before executing RDRAND. Like the closest
working example, `boot_state.rs`, this uses the current nightly's safe CPUID
intrinsic. The only unsafe block contains RDRAND and SETC together. Distinct
output operands capture the 64-bit word and carry; the assembly is neither
`pure` nor `preserves_flags`.

The private pure collector accepts an `Option<u64>` callback and permits exactly
10 attempts per word (one initial attempt plus at most nine retries). It copies
little-endian bytes, including a short final chunk. It never rejects a successful
zero. Missing support returns `Unsupported`; exhausted attempts return
`Unavailable`. Both errors clear the entire caller slice, including already
written bytes and untouched tail. This is observable output clearing, not a
promise to erase all compiler temporaries or register copies. No fixed seed,
clock, counter, software PRNG, or alternative source is used on failure.

Intel's primary [DRNG Software Implementation Guide, sections 3.3.1 and
5.2–5.2.3](https://www.intel.com/content/www/us/en/developer/articles/guide/intel-digital-random-number-generator-drng-software-implementation-guide.html)
specifies CPUID detection and carry-based success. CF=1 validates the result;
CF=0 means unavailable. Zero is not a failure test. The guide recommends bounded
retries; our bound is explicitly ten total attempts, avoiding ambiguity about
whether an initial attempt is counted. The destination on failure is ignored.

## Trust model and launch requirements

This API trusts the CPU implementation, microcode, and any VMM presenting CPUID
and RDRAND. It cannot detect a dishonest or defective source that asserts carry
while returning predictable bytes. RDRAND on hardware exposes a cryptographic
generator's output, not raw physical noise. CPUID availability and successful
carry do not independently attest entropy quality. No statistical output test
can establish the required trust or prove cryptographic entropy.

For the current pinned QEMU 8.2.2 TCG build, the source inspected on Spark 2 at
`/home/crab/qemu-tsc-deadline-invtsc/src/qemu-8.2.2` shows:

- `target/i386/tcg/int_helper.c:478`: the RDRAND helper calls
  `qemu_guest_getrandom`; success sets CF and failure clears it.
- `util/guest-random.c`: the ordinary nondeterministic path calls
  `qcrypto_random_bytes`. Explicit seeding selects GLib's deterministic Mersenne
  Twister instead. Replay can return recorded randomness, and recording saves it.
- `crypto/random-platform.c`: the Linux platform provider uses host `getrandom`
  when configured and available, with a platform initialization fallback to
  `/dev/urandom` or `/dev/random`. Provider errors propagate back to CF failure.

Thus the intended TCG entropy source is the trusted host OS random provider,
through the reviewed QEMU binary and its nondeterministic launch. The host,
VMM, build provenance, and launch controls are inside the trust boundary.
The collector bounds instruction attempts, not host syscall latency or VMM
execution time: the provider can block or retry interrupted host calls.

The old Nehalem launch does not advertise RDRAND. The parent must enable
`rdrand=on` **only for the separate v3 network CPU contract**, preserving v2.
Production v3 must reject QEMU `-seed`, record/replay configuration, and equivalent
configuration-injection routes. Neither CPUID nor this module enforces those
host launch requirements. Replay traces also expose generated secret bytes;
record/replay is not an acceptable production cryptographic mode.

Native TCP seed initialization and TLS cryptographic randomness must consume
successful fills and propagate errors. Failure must prevent initialization or
abort the affected cryptographic operation; cleared output is never a fallback
seed. Wiring the architecture export, network/TLS consumers, launch policy,
CPU selection, harness, and unsafe budget belongs to the parent.

## Verification and exact counts

Only three repository files were added: this ADR, the source module, and
`tests/architecture/src/entropy_tests.rs`. Source adds **one unsafe block, one
asm invocation, zero unsafe functions**. No exports or policy files were edited.
The tests are included as a child module by `entropy.rs` under `cfg(test)` so
they access the private collector without expanding the production API.

All compilation and execution occurred on Spark 2 (`spark-a862`) in the isolated
directory `/tmp/aluminos-entropy-MGxRSn`, with nightly-2026-10-26. No local build,
local test, QEMU run, ARM freestanding target/context build, agent, or commit was
performed. Native aarch64 host tests compile only the portable collector; the
x86 entry point is target-gated. Test threads were capped at eight; the x86
fixture used one codegen unit and `CARGO_BUILD_JOBS=8`.

Tests were written first. `red.rs` included them with no implementation: rustc
exited 1 with **11 compiler errors** (missing collector/error API), not executed
assertion failures. After implementation:

```text
rustc +nightly-2026-10-26 --edition=2024 --test arch/x86_64/entropy.rs -o entropy-tests
./entropy-tests --test-threads=8
7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

The seven tests cover empty requests, unsupported-source clearing without
sampling, legitimate zero, tail handling with untouched surrounding sentinels,
exact ten-attempt exhaustion, clearing after partial success, and success on
the tenth attempt with a fresh budget for the next word.

A separate `#![no_std]`/`#![no_main]` fixture calls the exact production `fill`
with 19 bytes, retains its result/output through `black_box`, and links:

```text
rustc +nightly-2026-10-26 --edition=2024 --target x86_64-unknown-none \
  -C panic=abort -C opt-level=1 -C codegen-units=1 fixture.rs -o entropy-x86.elf
llvm-objdump -d --demangle entropy-x86.elf
llvm-nm -u entropy-x86.elf
```

Link succeeded with no undefined symbols. The fixture emitted one unused-Result
warning at its `black_box` statement; production source emitted none. Inspection
and a disassembly assertion confirm **two CPUID sites**, the **ECX bit-30 test**,
and **ten unrolled RDRANDQ sites**, each immediately followed by **SETB** (the
disassembler's carry-condition synonym for SETC). The gate branches around
RDRAND on missing support; the tenth failure reaches whole-output clearing.
Logs and fixture remain in the runner directory: `red.log`, `green.log`,
`x86-build.log`, `x86-disassembly.log`, and `x86-check.log`.

Verified source SHA256:
`1e7f4fb4c05a4d8aeb7bf14ab594bcba590bdccfa3d3120ce2fd9ae65be2a22e`.
Verified test SHA256:
`74db798703834e26495d3f6a00d43190f603d32513a73be6ce6758509654a7c4`.

These results establish collector behavior and actual freestanding x86 code
generation/linkage. They do not establish guest entropy, TCP initialization,
TLS integration, or cryptographic runtime acceptance. Parent verification must
exercise the admitted v3 guest and consumer failure propagation, verify v2 is
unchanged, and retain exact launch/artifact evidence without logging secrets.
