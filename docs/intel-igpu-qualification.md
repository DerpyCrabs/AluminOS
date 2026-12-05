# Native Intel HDMI desktop qualification

Khadas Mind's **Intel Core Ultra 7 255H** (Arc 140T iGPU, PCI `8086:7d51`) runs
the native AluminOS desktop, DerpBird browser, Win64 Vulkan/DXVK/vkd3d-proton
workloads and vkQuake through **Mesa 27 ANV**, native GuC submission, Display 14
HDMI scanout (with hardware scaling and async flips) and VCS0 Vulkan Video.

## Supported scope

- **Bare-metal and VFIO**: Bare-metal deployment boots AluminOS directly on
  Mind's NVMe partition (see [physical-boot.md](physical-boot.md)). For VM
  testing, one physical GPU is selected per VM with `--gpu intel` or
  `--gpu nvidia` (NVIDIA keeps its pinned VFIO/QEMU/ROM setup; no multi-GPU
  path). Both use the same complete OS image and persistent system root.
- **Hardware contract**: Qualified for observed Core Ultra 7 255H PCI identity,
  fuse/HWCONFIG topology, pinned GuC firmware and gfx125 / Display 14 HDMI
  command contracts. Vulkan 1.3 (including async submission and timeline
  semaphores), VCS0 H.264 decode and Display 14 scaling are exercised on this
  device; DisplayPort and full Vulkan CTS conformance remain untested.

## Ownership and execution

- PCI/MMIO ownership, GGTT/PPGTT backing (with 2 MiB PPGTT page collapsing) and
  firmware buffers are explicit native leases. The GuC firmware parser bounds
  CSS/upload/signature data; hardware authentication remains GuC's
  responsibility.
- The driver reads live GMD, fuse topology, HWCONFIG and timestamp frequency,
  configures forcewake/cache/PAT/interrupt state, and submits through GuC CT
  and a streaming RCS queue with lock-free HWSP completion and IRQ-epoch BUSY
  fast-paths (no second execlists path).
- PPGTT replacement drains the queue and waits for full TLB invalidation before
  reusing backing. Null-initialized ANV heaps use a read-only zero page;
  removal restores zero mappings before release.
- The Mesa 27 ANV adapter (`toolchains/mesa/`) borrows the native Intel owner
  without Linux DRM/GEM/scheduler abstractions, using real Intel compiler, ISL,
  BLORP and video decoder libraries with persistent Fossilize shader caching on
  ext4.
- Shutdown uses ordinary Ctrl+Alt+Delete (or `remote_control.py reboot` on bare
  metal), joins input/audio services, disables and deregisters RCS, retires the
  C runtime and verifies the ext4 root. In VFIO mode the runner restores
  `i915`/GDM by default unless held explicitly.

## Measured baselines

| Workload | Configuration | Measured result | Reference / notes |
| --- | --- | --- | --- |
| **Cyberpunk 2077** | Bare-metal Mind (720p Custom, FSR2 Auto, RT off, 28W Psys PL1) | **44.29 avg** / 32.44 min / 57.31 max FPS (2,845 frames, 105.6 s warm run, `e2fsck` clean) | Linux Wine+ANV on same silicon: 18.54 avg / 13.62 min / 23.03 max FPS (**2.39× faster** after `05a2e416` GPU-Priority HWP + `8c8c3de1` non-draining incremental bind + `a2f405b8` Display 14 scaler fix; initial baseline `d8f40880` was 19.79 avg) |
| **Win64 graphics microbenchmarks** | Bare-metal Mind (Arc 140T vs Linux 7.3 + Wine 11.21) | Vulkan `1607–1646 FPS`, D3D12 `811 FPS`, D3D11 `638 FPS` | vs Linux wall time: Vulkan 0.234 s vs 7.40 s, D3D12 0.973 s vs 1.43 s, D3D11 0.615 s vs 1.38 s (commit `af48aee1`) |
| **vkQuake `demo1`** | Bare-metal Mind HDMI (1920×1280, IMMEDIATE, `-pinnedworkers 0,1,2,3`) | **258.2–283.2 FPS** (969 frames, clean exits across repeated launches) | Intel VFIO QEMU: 301.0–324.1 FPS vs Linux 201.0–307.3 FPS; A2000 VFIO: 620.7 FPS |
| **VCS0 H.264 decode & HDMI desktop** | Mind Intel VFIO (1920×1280 HDMI) | 527 frames decoded with zero CPU uploads; fullscreen/restore, scroll and two consecutive clean shutdowns | Verified alongside NVIDIA A2000 and `spark-3` VirtIO runs |
| **`intel-offscreen` triangle oracle** | Mind Intel VFIO (`64×64` red + `96×64` green generations) | Exact pixel-oracle match against integer edge equations, full resource teardown and clean shutdown | Covers optimal tiling, render passes, readback and fence ordering |

## Reproduction

```sh
# Unit & adapter regression suite (runs on Mind or spark-3)
./scripts/remote.sh intel-gpu-test --machine mind

# Physical device probe and QEMU Intel qualification
./scripts/remote.sh intel-gpu-check --machine mind
./scripts/remote.sh build --machine mind
./scripts/remote.sh run --machine mind --gpu intel --case intel-offscreen --timeout 30
./scripts/remote.sh run --machine mind --gpu intel --case browser --timeout 60
./scripts/remote.sh run --machine mind --gpu intel --case vkquake --timeout 90

# Bare-metal deployment and verification on Khadas Mind
./scripts/remote.sh deploy-physical --machine mind --ext4 /dev/nvme0n1p4 --bootnext 0006
python3 scripts/mind_verify.py

# Cross-architecture parity check
./scripts/remote.sh build --machine spark-3
./scripts/remote.sh run --machine spark-3 --case browser --timeout 45
```

Intel VFIO assignment temporarily interrupts Mind's local graphical session;
SSH remains the control channel, and a recovery timer guards against
coordinator loss. For long multi-run VM diagnostics, `intel-gpu-hold` /
`intel-gpu-release` avoid repeated host i915 rebinds.

## Artifacts and historical detail

- Current run reports, serial chronology and QMP/failure state live under
  ignored `target/remote-evidence/mind/` (start with `latest.json`).
- The detailed November 2026 chronological bring-up and vkQuake profiling diary
  (including per-run timestamps and earlier spark-1 archive paths) is preserved
  in Git history (`git show 8c8c3de1:docs/intel-igpu-qualification.md`).
