# AluminOS roadmap

The current system runs DerpBird with native WebUI, Mesa 27 Vulkan and Vulkan
Video, vkQuake, HDA and USB audio, NVMe and four-CPU SMP. Hardware baselines
include Intel ANV/GuC with HDMI scanout and VCS0, and A2000 NVK H.264 decode.
The separate A2000 720p120 rendering measurement reached 119.42 page-image
changes/s. [Measured workloads and development constraints](GOAL.md)

| Phase | Remaining milestones |
| --- | --- |
| 1. Agent experience | Shorten source-policy and filtered host-test cycles. Capture hardware fault diagnostics on Mind (x86_64) and the Sparks (aarch64). |
| 2. Kernel foundation | Deliver VM v2, automatic heap growth, x86 XSAVE/AVX2 and TEB separation, per-object waitqueues and a work-stealing scheduler. |
| 3. Native game path | Qualify Vulkan 1.3 with asynchronous submission and timeline semaphores. Measure multi-queue NVMe/ext4 throughput and game input through scanout. |
| 4. Flat-Space NT Host | Load PE64, connect `ntdll` to native NTSYNC and the object manager without `wineserver` IPC, then exercise Proton, DXVK and VKD3D-Proton. Compare Cyberpunk 2077 against Linux on matching hardware and settings. |
