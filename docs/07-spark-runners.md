# Build and execution runners

`scripts/remote.sh` is the shared entry point for remote builds, host tests,
VM runs and bare-metal deployment. Hardware inventory lives in
`scripts/machines.json`; each architecture builds one complete kernel image and
selects applications/diagnostics at runtime.

| Machine | CPU ABI | Hardware and role |
| --- | --- | --- |
| `mind` | `x86_64` | Khadas Mind (Intel Core Ultra 7 255H, Arc 140T iGPU) — bare-metal NVMe boot or Intel/optional NVIDIA RTX A2000 VFIO |
| `spark-3` | `aarch64` | **ONLY permitted ARM runner** (KVM + CPU/Skia + VirtIO-GPU 2D) and Wi-Fi supervision host for bare-metal Mind trials |

> **Do not use `spark-1` or `spark-2`**: `spark-1` runs personal services and
> `spark-2` hosts an LLM requiring 100% of system RAM. Never run builds, tests,
> or VMs on either host.

## Common workflows

- Build: `./scripts/remote.sh build --machine mind` and `./scripts/remote.sh build --machine spark-3`
- VM run: `./scripts/remote.sh run --machine NAME --case browser` (`browser-nvidia` is a compatibility alias for `browser`, not a separate image)
- Focused host tests: `./scripts/remote.sh host-test --target x86_64 --filter PATTERN`
- Bare-metal Mind deploy & verification: follow [physical-boot.md](physical-boot.md) (`./scripts/remote.sh deploy-physical --machine mind --ext4 /dev/nvme0n1p4 --bootnext 0006`) and run sequential app checks with `python3 scripts/mind_verify.py` (which uses `spark-3` as supervisor by default).

## Current verified hardware baselines

- **Bare-metal Mind (`x86_64`, Core Ultra 7 255H / Arc 140T)**: DerpBird +
  Display 14 HDMI scanout + VCS0 decode, native ext4+JBD2 (`e2fsck -fn` clean),
  Intel AX211 Wi-Fi, vkQuake (258–283 FPS bare-metal HDMI), Cyberpunk 2077
  (**44.29 avg / 32.44 min / 57.31 max FPS** at 720p Custom vs 18.54 avg FPS on Linux Wine+ANV — **2.39× faster**),
  Win64 Firefox Speedometer 3.0 (**22.2 ± 1.5**),
  Geekbench 7.1.0, ripgrep, SQLite and PostgreSQL 17.4.
- **`spark-3` (`aarch64`, KVM + VirtIO-GPU)**: Shared OS builds, host test
  suites, DerpBird browser + HTTPS/input/shutdown validation and persistent
  ext4 root verification.

## Evidence and completion rules

Images, build caches and persistent root transactions stay on the selected
runner. Local reports are collected under `target/remote-evidence/<runner>/`;
raw disks remain at the remote paths recorded in the reports. Always read
`latest.json` and its linked report before repeating a failed run.

A successful build is not a successful system test. Shared OS changes require
the same source revision to pass the affected workflow on both `mind` and
`spark-3`, including host validation and normal shutdown. See
[AGENTS.md](../AGENTS.md) for full rules.
