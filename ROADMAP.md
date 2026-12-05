# AluminOS roadmap

AluminOS runs as a single-address-space Rust desktop OS on bare-metal Khadas
Mind (`x86_64`, Intel Core Ultra 7 255H + optional NVIDIA RTX A2000 VFIO) and
`spark-3` (`aarch64` KVM/QEMU), with DerpBird, Mesa 27 Vulkan (ANV/NVK), native
ext4+JBD2, and the Flat-Space Win64 personality. See [GOAL.md](GOAL.md) for
completed baselines and development constraints.

| Phase | Status | Summary |
| --- | --- | --- |
| 1. Agent experience & diagnostics | Done | Fast `scripts/arch-check.py`, filtered `host-test`, structured `target/remote-evidence/` reports, bare-metal `scripts/mind_verify.py` and crash/fault capture. |
| 2. Kernel foundation (VM v2 & SMP) | Done | 2 MiB huge pages + atomic demotion, scoped `INVLPG` shootdowns, dynamic `TableStore`, per-CPU heaps, XSAVE/AVX2, `swapgs`/TEB separation, LRU/L3 worker placement. |
| 3. Graphics, storage & audio | Done | Mesa 27 ANV/GuC + Display 14 scaling + VCS0, NVK/GSP, 2D damage/occlusion compositor, HDA/USB audio mixer, native ext4+JBD2 (`data=journal`/`data=ordered`, 218+ recovery tests, 98k Linux interop checks). |
| 4. Flat-Space Win64 host | Done (core) | In-process PE64/DLL loader, SASOS multi-process core, vkd3d-proton/DXVK, WASAPI/waveOut, GDI32, Winsock2, Registry, 64-shard cache; runs Cyberpunk 2077, Geekbench 7.1.0, ripgrep, SQLite, PostgreSQL 17.4. |
| 5. Breadth, stability & polish | Active | Expand Win64/desktop application coverage, sustain multi-launch teardown reliability, refine multi-queue NVMe/ext4 performance, and keep `x86_64` + `aarch64` parity green. |
