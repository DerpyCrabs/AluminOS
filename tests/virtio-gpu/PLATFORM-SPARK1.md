# Spark1 platform mode milestone (2026-10-30)

Review scope: typed Display polling, GPU event acknowledgement, full repaint on
resize, sticky failure tests, authorized spark1 harness admission and real mode
replay. ADR0123 passed scoped parent review. This is not whole-platform acceptance.

Runner: spark-1 / spark-13c3, aarch64, nightly-2026-10-26, two Cargo jobs;
512MiB one-vCPU KVM guests. Added crab to kvm group and installed missing distro
QEMU/firmware/LLVM packages; no personal services restarted. Distro ARM QEMU hash
matches the pre-existing dependency pin. Source and all remote output:
`/home/crab/Projects/AluminOS-platform-d72254c1` (dedicated tree).

Reproduce with `PATH=$HOME/.cargo/bin:$PWD/target/platform-bin:$PATH` and
`CARGO_BUILD_JOBS=2`:

- `cargo test -p aluminos-virtio -p aluminos-display`: 68 tests pass (10 display,
  14 device, 18 GPU, 13 net, 13 queue). Missing mode API red retained locally
  under `artifacts/platform/mode-red-2.log`; green `input-green.log`.
- `cargo test -p xtask --bin xtask authorized_sparks_only`: 1 passes;
  runner-red.log first proves missing admission helper fails compilation.
- `cargo xtask run --target aarch64 --case gpu --timeout 120`: PASS, panel
  screenshot checked by harness and visually inspected. Frozen run:
  `target/xtask/logs/run-1793396455116498815-3690753`, boot evidence child
  `aarch64-gpu-1793396476018270580-3690753`.
- `python3 scripts/test-gpu-mode.py BOOT_EVIDENCE artifacts/mode-green-2`:
  PASS: 800x600, 1280x720, 640x480, 1024x768; real VNC SetDesktopSize,
  fenced guest markers, every pixel in QMP scanout verified. Output in remote
  `artifacts/mode-green-2/` with argv, serial, QMP and captures.
- Red guest uses identical probe and driver whose poll method returns None:
  frozen run `target/xtask/logs/run-1793396512822392601-3695409`, evidence child
  `aarch64-gpu-1793396533113210460-3695409`, remote `artifacts/mode-red/`.
  Same mode test times out on 800x600. Red deployment's source-manifest retains
  exact no-op driver; active local source was restored before further work.
- `cargo xtask run --target aarch64 --case input --timeout 120`: PASS; real
  key/pointer input, rendered interaction and PCI checks. Frozen run
  `target/xtask/logs/run-1793396546162911355-3698144`, evidence child
  `aarch64-input-1793396561809527287-3698144`.

All failed setup/build/test logs are retained under local `artifacts/platform/`;
remote frozen runs are retained, including missing LLVM tool / firmware input
failures. No latency improvement or Linux comparison is claimed by mode timings.
Shell must poll the API and rebuild its viewport on Some; this diagnostic is
not evidence for integrated browser resizing, disconnect policy or multihead.

## Exact strip submission cost

Regression `adjacent_damage_strips_use_one_transfer_and_flush_without_extra_pixels`
first failed (16 commands rather than 2), then passed alongside all 69 package
tests. Consecutive exact adjacent strips now share one transfer and one flush;
nonadjacent damage remains separate, with unchanged fences and DMA publication.

Matched ARM/KVM guest diagnostic: 32 same-image presentations, 16 adjacent
one-row strips per frame; identical 512MiB launch, firmware and toolchain.
Times exclude initial full paint; include backing rebind/detach and all fences.

| Viewport | Before total ms | After total ms |
| --- | ---: | ---: |
| 800x600 | 15.590 | 2.510 |
| 1280x720 | 20.564 | 3.971 |
| 640x480 | 16.678 | 2.246 |
| 1024x768 | 19.044 | 2.465 |

This is one matched diagnostic pair, not general UI latency or a Linux claim.
Every scanout pixel was checked after each batch. Remote raw output:
`artifacts/damage-before/` and `artifacts/damage-after/`; frozen runs respectively
`target/xtask/logs/run-1793396660796635103-3706001` and
`target/xtask/logs/run-1793396692134860135-3708828`. Source manifests retain exact
before/after driver and same probe code. Initial failing regression log is local
`artifacts/platform/damage-red.log`. No unfavorable run was removed.

Parent review confirmed the frozen before/after source manifests differ only in
`drivers/virtio/src/gpu.rs`, with identical probe code, and independently checked
all captured pixels and timing records. Supplemental ARM regressions also verify
horizontal/vertical merging, gaps, corner contact, reverse order and overlaps:
every source pixel changes, while only the exact damage union may reach scanout.
The pre-optimization driver fails the command-count assertion. All 20 GPU tests
pass with the optimized driver in a fresh target directory on spark-2:
`cargo +nightly-2026-10-26 test -p aluminos-virtio --test gpu --target-dir target/green`
in `~/Projects/AluminOS-parent-driver-review`.

Coordinator output is retained under `target/parallel-arm-integration/damage-review/`.
This includes an intermediate stale-artifact failure: restoring an older source
mtime with rsync left Cargo's prior binary fresh by timestamp. The final green
run uses a separate build directory, not that cached binary.
