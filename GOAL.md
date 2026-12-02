# Active goal

1. **Agent experience and diagnostics.** Shorten the source-policy and host-test
   feedback loops. Capture enough hardware fault evidence on x86_64 and aarch64
   to diagnose a failed run from its retained report.
2. **Kernel foundation.** Implement VM v2 with 2 MiB hugepages, targeted x86
   TLB invalidation (`invlpg`), demand paging, `PROT_EXEC` and reclaimable page
   tables. Grow the heap automatically. Support XSAVE/AVX2 and separate the
   thread environment block (TEB) from kernel use of `GS_BASE` on x86_64.
   Add per-object waitqueues and work stealing to the scheduler.
3. **Graphics, storage and input.** Qualify Vulkan 1.3, asynchronous submission
   and timeline semaphores. Improve multi-queue NVMe/ext4 throughput and verify
   the game input path through completed scanout.
4. **Flat-Space NT Host experiment.** Load PE64 applications with an `ntdll`
   backend that calls native NTSYNC and the object manager directly, avoiding
   `wineserver` IPC. Run Proton, DXVK and VKD3D-Proton workloads. The performance
   target is to beat Linux in Cyberpunk 2077 on matching hardware and settings.

## Completed baselines

- DerpBird `032f4b1c8cc` replaced Ladybird and has a native WebUI personality.
- The native mixer supports HDA and USB audio. On Intel Core Ultra 7 255H,
  vkQuake uses Mesa ANV with GuC and HDMI scanout. VCS0 supplies hardware video.
- On the A2000, NVK decoded a four-second silent H.264 720p60 clip with zero
  CPU uploads across play, pause, seek and replay (`mind/run.pnpfuQHo`).
  In a separate 40-second 720p120 rendering run, the measured rate was 119.42
  page-image changes/s (`mind/run.RIi7mgpG`). Both results apply to the
  recorded browser revisions and workloads.

Development constraints:

- Builds, executable tests and VMs run on Mind or the Sparks. The desktop hosts
  source editing, review, synchronization and Git commits only.
- Mind tests x86_64 with the A2000; the Sparks test aarch64 with a virtual GPU.
  Use the shared runner and preserve personal services and failed-run evidence.
- Completion requires full verification of the affected workflow on both
  architectures from the same changed sources; one-platform results are partial.
- Use `scripts/remote.sh`, existing build caches and bounded checks appropriate
  to the change. Read the latest linked report before another guest run.
- Driver code must be MIT; permissive BSD/Apache libraries are allowed. Preserve
  licenses and notices; do not copy incompatible driver code.
- Preserve the native ownership architecture. Avoid monitor-specific timings,
  unnecessary pixel copies and per-frame blocking waits.
