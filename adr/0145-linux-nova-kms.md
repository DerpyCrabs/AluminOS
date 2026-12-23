# ADR 0145. Rust callbacks for Linux Nova atomic KMS

## Context

The pinned Linux tree provides Rust GEM shmem objects and DRM registration.
The C atomic helpers expose plane, CRTC and connector callback tables through
bindgen. The GA106 display path needs those callbacks to accept Sway buffers.
This decision applies only to the Linux guest.

## Decision

Keep the typed display session, GSP messages, VRAM access and command encoding
in safe Rust. Confine the KMS callback boundary to
[`kms.rs`](../drivers/linux-a2000/kms.rs) and the Linux registration and
GEM glue in [the kernel patch](../drivers/linux-a2000/nova.patch).

* Allocate the pipeline with DRMM before initializing the mode configuration.
  Reverse cleanup keeps embedded objects alive through their destroy callbacks.
  Store only static callback tables and duplicate the fixed mode for DRM.
* Follow the DRM atomic helper contract for locked state and mapped GEM planes.
  Check format, source geometry, pitch, offset and the last byte accessed.
  Keep shared pixel storage behind a raw mapping. A producer can modify it.
  The synchronous copy must finish before the shadow access hook returns.
* Hold a registration guard through each Core operation. Stop admission before
  atomic shutdown. Keep the display pins until the GSP stops, including after
  an uncertain hardware completion.

## Consequences

Track the Rust FFI declarations and blocks in the per-file unsafe budget.
Review the patch separately because a patch is outside the Rust source counter.
Recheck callback types, layout, cleanup order and state locking on a kernel
upgrade. Validate the disabled and enabled KMS paths on the attached GPU.

## Core and firmware

Use the AluminOS 615.78.08 firmware set on GA106. Keep the signed inputs
and the R615 boot and RPC layouts together. The [Linux adapter](../drivers/linux-a2000/r615.rs)
owns the DMA storage through BooterUnload. Serialize the command queue in
Core. Expose typed operations to DRM so firmware and a future NVIDIA
userspace ABI can evolve independently of the experimental Nova UAPI.

## Guest userspace boundary

The separate [NVKMD module](../drivers/linux-a2000/nvkmd.rs) uses bindings
generated against the selected Mesa, libdrm and Nova headers. Only libdrm owns
its device list. The Rust factory copies PCI data and paths before returning.
The physical device owns its render file and the null-terminated sync type
list until Mesa calls its destructor. INFO reads use integer-only records with
exact sizes.
Each logical device gets a new DRM file. The callback tables in
[nvk_device.rs](../drivers/linux-a2000/nvk_device.rs) use the same generated
types as the factory. Mesa calls the destructors with pointers to the initial
field of the corresponding owned allocations. Form self-references only
after transferring the allocation to a raw pointer. Borrow the private
tail separately from the mutable Mesa base.

The per-device [address ledger](../drivers/linux-a2000/nvk_va.rs) retains
GEM owners across aliases. Deduplicate PRIME imports by handle on the same
DRM file. The qualified path shares buffers on one GPU. Keep the ledger
locked until synchronous submission completes.

* For the dedicated transfer queue, snapshot command words with volatile
  loads from a checked mapping. Translate supported linear transfers to
  GEM_COPY. The kernel checks both objects and builds C7B5 commands. If
  planning cannot represent the whole stream, submit it once via EXEC
  on the partner CE (subchannel 4) of the same GR context. Never retry
  a partially completed submission.
* Allocate non-exportable GPU-local memory from the GSP-delegated region
  with [file-local leases](../drivers/linux-a2000/local.rs). Zero each
  allocation including padding on the display CE before publishing it.
  Keep CPU mappings and PRIME on GEM. Allow a coherent system allocation
  if a local allocation cannot fit.
* For GR and NVDEC, EXEC snapshots range and push descriptors. Check each
  file-owned object, offset, virtual interval and push coverage before DMA.
  Mesa supplies the command stream in mutable GEM memory. The kernel does
  not validate individual GPU methods. Restrict this guest to trusted clients.
* Lease one of two [client slots](../drivers/linux-a2000/present.rs) to each
  submitting DRM file. Each has a separate page-table root shared by its GR
  and NVDEC channels. Display COPY2 has its own address space. Map coherent
  GEM scatter-gather pages for the submission. Wait for engine reports and
  FIFO retirement, remove mappings and invalidate the TLB before releasing
  references. Quarantine the queue and retain DMA owners on uncertain
  completion. Retain the DRM module along with its PCI cleanup callbacks
  and its Core dependency. Recovery currently requires a guest reset.

The GR context accumulates copies of NVK push descriptors up to the FIFO
limit and drains at every synchronization boundary. An incomplete method
must remain with its continuation. The kernel accepts up to 32768 ranges.
Resolve each binding to an index in a file-owned slot or SG table.
Build borrowed DMA ranges as the page-table walker consumes them.
No reference tied to the PCI guard survives the ioctl.
The file retains the last GR snapshot with its GEM references and the local
handle table locked across each submission. REUSE checks new pushes
against that snapshot and links the same detached subtrees. Local release,
video and a new snapshot revoke reuse. Only ESTALE before submission
permits retry with the full map. Each retirement still detaches all user
subtrees and flushes the TLB. A file close revokes the channel lease.

Only accept already satisfied DRM syncobj dependencies. Signal binary and
64-bit timeline objects after completion. Persistent VM_BIND, asynchronous
dependencies and cross-device dma-buf synchronization remain open.

Cyberpunk uses the original Mesa GR initialization. Suppressing privileged
register setup for the second context also affected the first context and
was followed by MMU faults on draws. Keep Sway on Pixman for both NVK
benchmark runs. NVIDIA WSI requires a compositor with linux-dmabuf and
uses Sway with Vulkan. This separate control also supports a standalone
[VRAM test](../scripts/a2000-linux/check-vram.rs). The guest probe also
uses the CUDA Driver API to compile PTX, launch a kernel and verify memory
with synchronous transfers. NVIDIA libraries run in the guest process.
See the [hardware report](../docs/research/linux-rtx-a2000-rust.md).

## R615 compatibility and execution

Only the ICD diagnostic opts into the [Rust RM adapter](../drivers/linux-a2000/rm.rs).
The official kernel and the Nova adapter run in separate boots. Use the
unmodified userspace library to discover missing requests. Reject unhandled
classes and commands. An RM handle is meaningful only on its owning file.
Control and GPU files may be linked only after checking both file identities.
The sysfs link points to the live module. Procfs advertises that it leaves
device permissions to guest-init. Both entries disappear on driver removal.
The unsafe boundary covers those kernel registrations, seq_file writes and
conversion of a validated fget reference for non-positional I/O.
[Character devices](../drivers/linux-a2000/rm_chr.rs) use 195:255 and 195:0.
Their unsafe operations initialize the publication lock once, bridge VFS
callbacks to owned file state, and manage class, cdev and devtmpfs lifetimes.
The VFS pins the module. Delayed opens must match the published cdev identity.

Keep render queues under a separate lock from the scanout session. At probe,
move the queues into their owner before publishing DRM. Neither path takes
the other's lock during submission. Both serialize through the memory manager
for PRAMIN, DMA and TLB updates. Display staging and waiting for the window
notifier need only display-owned resources. The KMS callback still returns
after the new frame has latched.

Share one restricted GR access map per GPU across both address spaces.
Only the first promotion initializes its contents. Keep the other client's
command storage, page tables and object handles private. Use separate
kernel-held BAR1 leases for VRAM page table mirrors and a coherent CPU shadow
for validation. User mappings hold their own revocable lease for the VMA
lifetime. No userspace request can select a physical BAR offset.

On a small BAR, the private NVK build exposes separate coherent upload
and cached readback types on the system heap. Prefer a CPU-visible VRAM
lease for private uploads within the configured window. Retain the GART
fallback under pressure. Keep the upstream three-entry memory type layout
and build both modified NVK objects outside the stock archive.

Hold the display queue and scanout pins throughout a COPY2 upload. Release
the memory manager while polling its coherent completion word. Reacquire
it for GET verification and VRAM readback before publishing the window.

Seed both alternating scanout buffers in full. Compare 64-byte blocks with
the last staged image, retaining the previous bounds as well. COPY2 then
updates the union of both changes on the older pin. Check the last word
of that transfer through PRAMIN and discard damage history on disable.

Obtain ZCULL geometry from GSP once, validate it, and publish the same
geometry to NVK through DRM_NOVA_INFO_ZCULL. Bind separate, pinned VRAM
storage for each GR channel before scheduling. Validate the size on both
channels and compare the userspace log with the firmware report.

For RM discovery, resolve ownership under the registry lock after copying
input. Translate legacy indirect lists to bounded inline R615 queries.
The Core checks selectors independently. Only the kernel chooses the GSP
object. Return results after releasing the registry lock. Shared VA policy
and exported pages use retained references so closing the source handle
does not invalidate the other client's state.

The assigned PCI function uses rm_compat=1 in the diagnostic guest. Device
nodes stay disabled by default. Only the USERMODE_A class authorizes the
fixed GA106 BAR0 window. The VFS boundary pins the inode, binds one grant
to the opening mm, installs UC- PFNs on fault and revokes them under the
same registry lock before releasing the owning object. The verified window
is the only source of PFNs. RUSD and ordinary system pages instead use
vm_insert_page, with VM_MAYWRITE cleared for RUSD. An existing system
mapping retains the page on FREE. It can never attach to a reused handle.

The RM object table distinguishes the client's numbers from Core's private
0xd1xxxxxx names. A virtual space and its aliases share one directory.
Unbind the PDB and wait for the GSP response before releasing its backing.
Teardown with an unknown detach result quarantines that allocation.

The opt-in RM device keeps a channel's GPFIFO mapping busy through
confirmed FREE. A failed detach retains the directory, notifier and USERD.
The driver assigns a private instance and an unused physical channel ID.
Only full schedule transitions are allowed after a successful BIND.
Register two private method buffers with the group and keep both pinned
until confirmed FREE. One GR context owns a single PDB for all shares.
Mask MULTI_VAS_PER_CHANGRP in client-visible FIFO capabilities. Initialize
MAIN, PM and PATCH once for that context. Send only IDs and VAs for
existing buffers and align ATTRIBUTE_CB to its rounded power-of-two size.
The R615 work-submit notification uses a pinned system page. Its aligned
atomic stores publish the timestamp and token before the status field.
The local CPU mapping ends in the same scope. The same lifetime rule
applies to initializing aligned semaphore thresholds. Reject DMA mappings
that need explicit synchronization before exposing the pages to the ICD.


On GA106 route the legacy HOST notification to the nonstall vectors of
the supported host-driven engines. Derive their masks from the actual
R615 table. A subscriber inherits no earlier pending notifications.
Subscribe and revoke shared bits under the IRQ lock. Wake a semaphore
listener without fabricating a completed semaphore value.

Keep 64 KiB sparse reservations in the PDB owner's registry. A sparse
hole reads as zero. Bind a real BIG page only after checking all sixteen
component pages, then restore the hole on unmap. Release the reservation
after its overlays and after TLB invalidation. Retain the poisoned owner
if completion cannot be confirmed.

For NVOS32 on GA106 with raw 64 KiB compression support, accept color
compression for dedicated local textures requesting COMPR_ANY. Return
kind 8 for both the allocation and its matching VA reservation. Require
a full, aligned mapping of the same kind on a pinned raw VRAM lease.
Keep CPU, PRIME and ordinary small-page mappings out of this path.
Retain the uncompressed layout for shared pools and sparse aliases.

For externally managed ICD address spaces, promote each GR channel in a
group before its first engine allocation. Initialize the physical context
once, then submit only existing buffer IDs and virtual addresses for each
sibling. A VEID in RAMFC alone does not establish a WFI header. Keep the
display enumeration test independent from the offscreen triangle and
texture readback so that failure of direct display remains observable.

For R615 Wayland, a private block-linear GEM owns an uncompressed VRAM
lease. Block shmem mapping and foreign DMA access to this object. After
waiting on producer fences, KMS passes a reference to COPY2 to convert
it into the inactive linear scanout buffer. Retain the source through
DMA retirement and quarantine it on uncertain completion. The scanout
pair stays pinned through the window's UPDATE. Zero-fill shares the
COPY2 queue lock and may run while the display waits for UPDATE.
Monitor head zero through NVC37E_GET_LINE, counting a wrap only on an
active line. Sampling can miss a complete refresh under scheduling delay.

For single-GPU CUDA, explicitly mapped UVM memory shares the client PDB.
Pin its RM objects and imported user pages until the mappings retire.
Only a live compute channel authorizes its reflected scheduler page and
exception subscription. Limit 83DE to the owned C7C0 exception mask.
Forward compute preemption mode to GSP. Coalesce CUDA clock-limit requests
per logical device onto the one physical DEVICE, with cleanup on last
release. This path has no fault-driven memory migration or peer DMA.

Measure the complete Cyberpunk benchmark on the assigned GPU. Match CPU
affinity and image quality, retain frame times and compare both game and
CSV averages without rounding. A change to NVK memory types affects the
comparison even on an unchanged kernel. Keep the default Nouveau build
intact for the reference run.
