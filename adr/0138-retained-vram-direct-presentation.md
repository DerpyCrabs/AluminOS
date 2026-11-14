# Retained VRAM and direct presentation boundaries

Direct WSI presents registered, uncompressed tiled images without copying them
into a separate scanout buffer. Each output owns its progress task and serializes
old and replacement swapchains. An image remains unavailable until a later flip
retires its display ownership; GPU producer fences precede display publication.
A failed presenter retains its images, connection and window claim until reset.

The reviewed unsafe boundaries have these obligations:

- GR submission slots retain distinct commands and engine fences. Engine
  completion and FIFO consumption both precede slot or backing reuse.
- Sized mappings validate alignment, checked extents and owned subranges.
  Unmap and translation invalidation precede VA or physical lease reuse.
- BAR1 allocations retain pool subleases before fallible publication. CPU
  pointers remain inside those leases; uncertain failures quarantine ownership.
- Compressed allocations scrub through a plain mapping before retagging.
  Free reverses the mapping and scrubs before releasing the heap extent.
- Display registration pins the allocation before descriptor publication.
  Current and pending images cannot unregister or free. Pool write leases are
  distinct from persistent imports and retire only after display notification.
- Mesa callbacks use the retained owner, bounded descriptors and caller-owned
  output pointers. C producers keep command/image backing alive through receipts.
- Surface creation transfers an owned temporary window reference across C
  enumeration and allocation callbacks. Every return releases it; successful
  surfaces retain their own reference. Concurrent connection callbacks borrow
  shared Rust state, while disconnect releases its Box only after C succeeds.

Two independent focused reviews covered the added GR/BAR1/display and ABI/owner
boundaries. The raw-window lifetime assumption found during review was replaced
with explicit ownership and an executable C bridge regression. Updated budgets
are exact counts, including declarations and qualification code, not spare
capacity or a substitute for future ownership review.

Reproduction uses the normal remote arch-check and NVIDIA host suite. Focused
WSI, window-claim and application bridge tests run on Spark; hardware direct
scanout and timeline qualification run on Mind with SMP. Evidence remains under
ignored target/vkquake-port and target/remote-evidence. Physical visual correctness
and comparative performance remain separate acceptance requirements.
