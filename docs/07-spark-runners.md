# 07 · DGX Spark dev/test runners

Set up 2026-10-26. Three NVIDIA DGX Sparks (GB10, 20× Cortex-X925/A725, 121 GB RAM, 3.7 TB NVMe, Ubuntu 24.04, aarch64). Spark 1 also hosts personal services and inference. Current user direction authorizes isolated development, builds and tests on all three hosts, including ARM/KVM and x86/TCG guests; existing services stay running. See [the active goal](../GOAL.md) and [A2000 operation](vfio-a2000.md). Historical x86 instructions below describe earlier checkpoints.

| Alias (from this desktop) | Host | LAN IP | Private link from Spark 1 | Role |
|---|---|---|---|---|
| `spark-1` | spark-13c3 | 192.168.8.238 | — | services plus isolated development/build/test capacity |
| `spark-2` | spark-a862 | 192.168.8.101 | 10.77.0.2 | AluminOS runner |
| `spark-3` | spark-acb5 | 192.168.8.166 | 10.78.0.3 | AluminOS runner |

SSH: aliases in `~/.ssh/config`, key `~/.ssh/dgx_spark_ed25519`, user `crab`, passwordless sudo on all three. Sparks 2/3 reach each other and Spark 1 over the 200 GbE links (10.77.0.x / 10.78.0.x).

Installed on Sparks 2 and 3: `qemu-system-arm`, `qemu-system-x86` (8.2.2), `qemu-utils`, `ovmf`, `qemu-efi-aarch64`, `build-essential`, `clang`, `lld`, `llvm`, `pkg-config`; `crab` in group `kvm`; rustup nightly with `rust-src`, `llvm-tools`, targets `x86_64-unknown-none` and `aarch64-unknown-none`. KVM is built into the NVIDIA kernel and works (`info kvm` → enabled). x86 QEMU on these hosts is TCG only.

The x86 test harness now requires the private patched QEMU described in
[ADR0015](../adr/0015-tcg-tsc-deadline.md), installed on spark-2 at
`~/qemu-tsc-deadline-invtsc`. See its [build and proof instructions](../board/qemu-q35/qemu-patches/README.md).
The harness pins the exact reviewed executable and complete ROM manifest in
`xtask/dependencies.txt`; `QEMU_DEADLINE_ROOT` on the runner changes only the
installation path. An alternate runner must receive the identical verified
artifacts or complete explicit review of a new build hash. System QEMU packages
are not replaced. ARM/KVM continues using the installed QEMU.

## Measured boot-to-panic (Linux kernel, no rootfs, Spark 3)

| Guest | Accel | Wall | In-guest kernel time |
|---|---|---|---|
| aarch64 (Ubuntu 7.0 kernel, 68 MB) | KVM, 4 vcpu | 0.34 s | 0.077 s |
| aarch64 same | TCG, 4 vcpu | 2.13 s | 0.947 s |
| x86-64 (this desktop's Arch 7.2 kernel) | TCG, 4 vcpu | 4.96 s | 2.41 s |
| x86-64 same | TCG, 1 vcpu | 5.41 s | 2.90 s |

TCG is ~12× slower than KVM in guest time on this hardware. An x86 Linux kernel boots under TCG in 5 s; AluminOS test images will be far smaller. Kernel and driver tests under x86 TCG are fine here. Ladybird-in-guest runs will want the aarch64/KVM path (`board/qemu-virt`) or Mind. Executable tests do not run on the local desktop.

## Use

Builds use one persistent `~/Projects/AluminOS-build` directory on each runner.
`./scripts/remote.sh run --target aarch64 --case pass` syncs changes, reuses
Cargo/native compiler outputs, and verifies a fresh KVM guest. Use
`build --target x86_64 --case block` for the Spark2 cross-build and the existing
`tests/x86-platform/kvm_block.py` pack/run commands for the native mind KVM check.
`host-test --target x86_64` runs the native host suites on mind with the same pinned
Rust toolchain. The main xtask guest launcher still requires a Spark; the old
`remote.sh test --target all` example is not a qualified native mind VM pipeline.

ARM `--runner spark-1`, `spark-2`, or `spark-3` selects the host. Spark1 uses two
build jobs and the other Sparks use four. ccache is installed on all three and
is used by shell/derp C++ builds. No services are restarted. The wrapper sync
removes deleted source files but protects build caches; evidence retrieval fetches
only the current run and excludes unchanged compiler/emulator inputs.
See [measurements and regression commands](../tests/build-pipeline/README.md).

The wrapper forwards explicit ALUMINOS_ARM_TRIAL_STORE, shell compile commands/
assets, derp origin/root, audio QEMU/slirp/platform/codec/memory and diagnostic
plan settings as literal values across SSH. These paths and loopback origins
refer to the selected runner; the wrapper does not copy compiler caches or start
a backend. ALUMINOS_ARM_BROWSER_CANDIDATE or --browser-candidate supplies the
explicit candidate. ARM tests exercise the actual remote body with fixture Cargo,
checking space/quote/substitution-containing paths remain unchanged and do not
execute. No guest result follows from these transport tests.

Historical x86 browser demo: `./scripts/remote.sh demo` from the desktop, or
`cargo xtask demo` in a provisioned Spark2 checkout. This defaults to x86 Browser
and 290 seconds, running the same complete verification as the explicit browser
case. ARM/all and weaker case overrides are rejected. Source snapshots, pinned
browser inputs and original requested arguments are retained per invocation.
The broader runner examples below are historical; use the current build/KVM
commands above. The integrated ARM desktop demo remains under
qualification; the historical default has not been relabeled as that demo.

- Agents on a Spark build with `cargo` for both targets and run `cargo xtask test` locally: x86 images under TCG, aarch64 images under KVM.
- From the desktop: `ssh spark-3 'cd ~/Projects/AluminOS && cargo xtask test'`. Record/replay (`-icount ... rr=record`) is TCG and works for both targets.
- The two runners are independent; split the test matrix across them (e.g. spark-2 x86 TCG, spark-3 aarch64 KVM + record/replay).

## Spark 1 QEMU setup (2026-10-26)

Installed qemu-system-x86/qemu-utils 8.2.2 and ovmf 2024.02-2ubuntu0.10.
Copied the existing reviewed deadline binary and complete pc-bios resource tree
from Spark 2 to `~/qemu-tsc-deadline-invtsc`. The copied binary reports 8.2.2 and
SHA256 `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`.
Installed CODE/VARS match the current dependency pins. No service was restarted.
This establishes installed artifacts, not a successful AluminOS guest run on
Spark 1. The current remote wrapper still builds/runs x86 on Spark 2.
