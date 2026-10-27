# ARM KVM PTP wall clock

`arch/aarch64/wall_clock.rs` implements `unix_nanos() -> Result<u64, Error>`
using fresh KVM SMCCC PTP samples. Parent owns module publication, board/TLS
integration, unsafe-budget accounting and actual guest exercise. No wall-clock
runtime success is claimed by these host tests.

Each request checks SMCCC major 1, minor >=1, the exact KVM vendor UUID and the
PTP bit (function 1) of the vendor feature bitmap. Unknown hypervisors, absent
features and negative feature/error words fail closed. PTP is requested with the
virtual-counter selector 0. The returned low 32 bits of x0 and x1 encode the high
and low halves of **real Unix nanoseconds**, rather than seconds plus nanoseconds.
All these calls are SMC32: undefined upper register halves are ignored, matching
Linux's discovery ABI. `x0.low32 == 0xffffffff` reports unavailable; other negative
signed high words reject as invalid encoded time. Nonnegative ktime_t values,
including epoch zero, are representable. No date plausibility guess is added.

x2/x3 are the matched counter snapshot and are deliberately unused by this direct
API. There is no assumption that CNTVCT/CNTPCT began at guest reset, no subtraction
of guest uptime, no counter extrapolation and no cached wall-time anchor. A fresh
read can reflect host wall-clock adjustments; no monotonic-clock claim is made.
The trusted host's time accuracy remains a platform premise. HVC is usable only
under the established EL1 KVM HVC conduit; it is not a portable trap-safe probe.

The HVC wrapper follows the closest existing example, `aarch64/entropy.rs`:
explicit x0..x3 results, zero unused arguments x2..x7, C ABI caller-save clobbers
(including volatile integer/SIMD registers), with no pure/nomem/preserves_flags
assertions. SP/callee-save preservation follows SMCCC. No allocation or shared
mutable state is introduced.

## Primary protocol sources

Reviewed Linux **v7.0**, commit
`028ef9c96e96197026887c0f092424679298aae8` (annotated tag
`3131ff5a117498bb4b9db3a238bb311cbf8383ce`). Exact retained files and SHA256s are in
`evidence/primary/` and `evidence/primary-source.sha256`. Tag lookup and independent
commit-path byte comparisons are retained; no tag-signature authentication claim
is made.

- [arm_arch_timer.c](https://github.com/torvalds/linux/blob/028ef9c96e96197026887c0f092424679298aae8/drivers/clocksource/arm_arch_timer.c#L1246): `kvm_arch_ptp_get_crosststamp`, signed high-word error check and nanosecond reconstruction.
- [hypercalls.c](https://github.com/torvalds/linux/blob/028ef9c96e96197026887c0f092424679298aae8/arch/arm64/kvm/hypercalls.c#L18): host `ktime_get_snapshot`, architected-clocksource requirement, selector validation and real/counter halves. Unsupported paths retain the negative default result.
- [arm-smccc.h](https://github.com/torvalds/linux/blob/028ef9c96e96197026887c0f092424679298aae8/include/linux/arm-smccc.h): exact IDs, UUID and low-word UUID packing; virtual counter 0 and physical 1.
- [kvm_guest.c](https://github.com/torvalds/linux/blob/028ef9c96e96197026887c0f092424679298aae8/drivers/firmware/smccc/kvm_guest.c#L16): UUID check followed by vendor feature bitmap.
- [smccc.c](https://github.com/torvalds/linux/blob/028ef9c96e96197026887c0f092424679298aae8/drivers/firmware/smccc/smccc.c#L70): UUID comparison after vendor UID call.

Spark3 host was recorded as `7.0.0-1019-nvidia #19~24.04.2-Ubuntu`, with
`arch_sys_counter` selected. Full uname/compiler record is in
`evidence/spark3-host.txt`. These primary upstream sources specify the protocol;
they are not asserted to be the complete Ubuntu/NVIDIA host source derivative.

## Verification on Spark1 only

Retained run: `spark-1:/home/crab/Projects/AluminOS-arm-wall-clock/`.
Toolchain reused the pinned `nightly-2026-10-26` installation at
`/home/crab/Projects/AluminOS-arm-entropy/toolchain/`; rustc reports
`1.101.0-nightly (76456a688 2026-10-25)`.

```sh
rustc --edition=2024 --test source/arch/aarch64/wall_clock.rs -o protocol-tests
./protocol-tests
rustc --edition=2024 --crate-type lib --target aarch64-unknown-none --emit=obj \
  -C opt-level=2 source/tests/arm-wall-clock/compile.rs -o wall-clock.o
aarch64-linux-gnu-objdump -dr wall-clock.o
```

Six pure protocol tests pass: exact discovery order/ABI and genuine nanosecond
assembly; version/UUID rejection before later calls; missing features and error
rejection; SMC32 upper-half handling; service/negative timestamp rejection; epoch
and signed-time bounds plus fresh samples. ARM freestanding compilation passes.
Disassembly retains four HVC instructions and the expected 32-bit checks/64-bit
assembly. Logs, compiler identity and hashes are retained in `evidence/`.
Commands were single-process, below the maximum eight jobs. No local builds/tests
or guest run occurred in this task.
