# Active goal

## Completed baselines

1. **Kernel foundation (VM v2 & x86_64 runtime)**: 2 MiB huge pages with atomic
   block demotion, scoped `INVLPG` TLB shootdowns, dynamic `TableStore` growth,
   automatic per-CPU heap growth, XSAVE/AVX2 enablement on BSP/APs, `swapgs`
   kernel-GS / Win64 TEB separation, balanced HWP EPP, and least-loaded L3/LRU
   worker placement.
2. **Graphics, audio & display**: DerpBird (`032f4b1c8cc`) with native WebUI
   personality; Mesa 27 Vulkan and Vulkan Video via ANV/GuC on Intel Core Ultra
   7 255H (Display 14 HDMI scanout + hardware scaling + VCS0 decode) and
   NVK/GSP on NVIDIA RTX A2000; retained scene graph with 2D damage tracking
   and occlusion culling; native HDA and USB audio mixer; vkQuake timedemo.
3. **Native ext4 + JBD2 storage**: Full native ext4 with `data=journal` and
   `data=ordered` (up to 4 MiB), passing 218+ recovery/power-cut tests verified
   with `e2fsck -fn` and 98k Linux 7.3.1 interop checks, plus a unified
   64-shard clean-read + write-back page/dentry/stat/dir cache.
4. **Flat-Space Win64 personality**: Direct in-process PE64/DLL loader and
   SASOS multi-process core without `wineserver` IPC, supporting Direct3D/Vulkan
   via vkd3d-proton/DXVK, WASAPI/waveOut audio, GDI32 2D, Winsock2, and
   Registry. Verified on bare-metal Khadas Mind with Cyberpunk 2077 (beating
   Linux 720p FPS and load time), Geekbench 7.1.0, ripgrep (`rg.exe`),
   SQLite (`sqlite3.exe`), and PostgreSQL 17.4 (`postgres.exe`).

## Ongoing priorities

- **Win64 & desktop breadth**: Broaden multi-process Win64 compatibility,
  desktop browser/app workloads, and sustained stability across repeated
  launches and clean teardown.
- **Storage & I/O performance**: Continue optimizing multi-queue NVMe and ext4
  throughput and durability on bare-metal Mind and `spark-3`.
- **Cross-architecture verification**: Keep shared OS workflows green on both
  Mind (`x86_64`) and `spark-3` (`aarch64`) from the same source revision with
  fast diagnostics and retained hardware fault capture.

## Development constraints

- Builds, executable tests and VMs run on **Mind** (`x86_64`) or **`spark-3`**
  (`aarch64`). Never run workloads on `spark-1` or `spark-2`. The desktop hosts
  source editing, review, synchronization and Git commits only.
- Completion of shared OS changes requires verification on both Mind and
  `spark-3` from the same source revision, including host validation and normal
  shutdown.
- Use `scripts/remote.sh` and `scripts/mind_verify.py`, reuse build caches, and
  read `target/remote-evidence/<runner>/latest.json` before repeating a run.
- Driver code must be MIT; permissive BSD/Apache libraries are allowed. Preserve
  licenses and notices; do not copy incompatible driver code.
- Preserve the native single-address-space ownership architecture and one
  complete OS image per architecture.
