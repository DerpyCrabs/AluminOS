# NVIDIA queue and lifetime audit

Source review of AluminOS `8fa4ad95`. These are Rust control-flow findings. The failure sequences below are derived from source and have not been injected on hardware. The adjacent ledger is standalone. It does not change these Rust paths.

## Findings

### A bad fence query can consume a display control reply

[The native poll callback](../../../mesa_gpu.rs#L243) accepts any serial representable as u32. [GR poll_serial](../../nvidia_gr_channel.rs#L566) returns Invalid for zero or a future serial without faulting the queue. [render_poll_commands and render_poll_engine_commands](../../nvidia_retained_render.rs#L645) call [report_engine_fault](../../nvidia_retained_render.rs#L670) on every error. That diagnostic assumes a quarantined channel and removes the next packet from the shared firmware queue without checking its owner. [queue_try_receive](../../nvidia_probe.rs#L1765) advances RX and writes the new tail.

A [performance renewal can overlap a flip](../../nvidia_probe.rs#L2837). If its reply is at the head when an invalid poll arrives, the diagnostic consumes the reply, leaving [poll_finish](../../nvidia_probe.rs#L2857) waiting for an already consumed sequence. A later timeout poisons control. Reject invalid receipts before fault reporting. Give the control owner sole responsibility for routing replies, even on real engine failures. A regression should enqueue a renewal reply, poll serial zero, then complete that same renewal.

### NVDEC accepts a mismatched PUT readback

[video_userd](../../nvidia_video_channel.rs#L199) writes PUT and returns the register readback. [video_begin_commands](../../nvidia_video_channel.rs#L116) discards the value, rings the doorbell and creates a pending receipt even if the register still contains the old PUT. Both [GR](../../nvidia_gr_channel.rs#L487) and [retained Copy](../../nvidia_probe.rs#L2764) compare against the expected next index first. A successful MMIO call returning the wrong value can therefore report submission success followed by a timeout. Compare the readback and quarantine uncertain publication. Never roll back a possibly visible range.

### Busy VRAM allocation can poison the owner after allocating storage

[render_allocate_vram_backing](../../nvidia_retained_render.rs#L306) waits for firmware control, reserves a heap extent, consumes a handle, registers it through RM and sets `control.failed` before [attach_vram_sized](../../nvidia_gr_channel.rs#L107) checks GR pending work or NVDEC's external VM hold. With a pending command and successful RM allocation, the first check in attach returns Denied. The early return retains the extent and leaves control poisoned, so [render_poll_commands](../../nvidia_retained_render.rs#L645) cannot retire the original work. The native [allocation callback](../../../mesa_gpu.rs#L112) treats this as terminal. Check VM admission before side effects under the same owner. Keep quarantine for uncertain RM or page-table changes. [RAM allocation](../../nvidia_gr_channel.rs#L84) already checks before allocating.

### Pending serial alone cannot establish quiescence

[GR begin](../../nvidia_gr_channel.rs#L468) sets its failure flag before publication, then writes PUT and the doorbell before recording the pending slot. On the first failed doorbell after a successful PUT, [pending_serial](../../nvidia_gr_channel.rs#L563) still returns None. It also ignores [NVDEC external_busy](../../nvidia_gr_channel.rs#L380). [Pool cancellation](../../nvidia_retained_render.rs#L534) and [direct registration eligibility](../../nvidia_retained_render.rs#L334) rely on this partial check. Cancellation can drop a checkout even though the channel itself rejects further use. This is a local guard gap. The caller must revoke producers and the import remains registered, so the trace alone does not establish a physical use-after-free.

Similarly, [close_render](../../nvidia_retained_render.rs#L957) checks display leases and [video queue state](../../nvidia_video_channel.rs#L188) but does not check the GR failed flag or drain its pending prefix before RM teardown. [Shutdown](../../nvidia_retained_shutdown.rs#L107) depends on external producer shutdown, consumes the device, blanks outputs and [requires FLR and DMA disable before reclaim](../../nvidia_retained_shutdown.rs#L201). Keep those protections. Record committed ranges before device visibility, stop admission on uncertain publication and require explicit drain or quarantine before hardware retirement.

## Existing protections to preserve

- [FIFO packing](../../nvidia_gr.rs#L224) validates every push before writing descriptors. [Capacity and GET](../../nvidia_gr.rs#L340) use at most 511 outstanding entries and a fresh observation inside the live arc. [Channel admission](../../nvidia_gr_channel.rs#L421) also limits completion storage to 32 slots and checks serial exhaustion. I found no ordinary GR ring overwrite or serial wrap under the serialized owner.
- [Engine readiness](../../nvidia_gr_channel.rs#L521) joins required GR, compute and CE semaphores. [Full retirement](../../nvidia_gr_channel.rs#L495) additionally requires GET passage. NVDEC and CE remain single-flight. Timeouts retain failed owners. A generic engine-ready notification cannot free command storage.
- [Pool checkout](../../nvidia_scanout_pool.rs#L24) is distinct from import lifetime. [Import removal](../../nvidia_retained_render.rs#L559) keeps the display-owned mapping, and [retention](../../nvidia_gr_channel.rs#L166) rejects pending work and aliases. [Direct image removal](../../nvidia_direct_scanout.rs#L117) checks both current and pending output state. Keep physical display ownership through replacement or blank acknowledgement.
