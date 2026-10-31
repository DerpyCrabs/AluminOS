# Desktop integration delta review

Parent review of worker-authored native changes in `6a208f9..7fa1b3a` (24
commits). This is the periodic source audit, not full desktop acceptance. The
parent-authored Ctrl+L frontend is outside independent source-review scope;
its ARM bundle tests pass but physical chord acceptance is still required.

Ten source files were selected by sorting the SHA256 of `7fa1b3a:<path>` from
changed production Rust/C++/frontend files, excluding host tooling and the
parent's frontend. No file was touched in more than five commits in this range.

| Sample | Reviewed boundary |
| --- | --- |
| `board/qemu-virt/mod.rs:90` | Separate ordinary/read-only/observation-fault contracts; ordinary profiles keep their existing contract. |
| `personality/derp-desktop/Bindings.cpp:132` | Diagnostics follow typed calls; paths do not become an RPC or serialized native service. |
| `kernel/src/main.rs:728` | Only the explicit block feature takes the initialized device into the finite diagnostic. |
| `kernel/src/acpi_guest.rs:175` | One modern1042 requester, authenticated handoff, existing retained native DMA; boot1001 stays unclaimed. |
| `drivers/virtio/src/block.rs:85` | Copied write admission, strict acquired completion/status, sticky fault and retained queue ownership. |
| `kernel/src/virtio_device.rs:345` | Existing permanently retained DeviceBuffer and scalar access; observation hooks compile out normally. |
| `kernel/src/block_fault.rs:46` | Only exact known scalar observations are altered after acquisition; unexpected real metadata passes through. |
| `apps/derp/frontend/native-paste.ts:19` | Direct native clipboard snapshot; ordinary host app file jobs; pending transfer owns close-flush promise. |
| `kernel/src/block_guest.rs:126` | READ-only fault diagnostic checks actual frame availability after driver drop, without claiming reclaim or natural device failure. |
| `kernel/src/pci_device.rs:275` | Existing affine native Device capability; no new public numeric/raw authority. |

## Invariant checklist

1. I1/I2/I8: no process, privilege/address-space boundary, native byte protocol,
   socket service or daemon was introduced. The existing host derp HTTP API is
   external application traffic. Clipboard and window ownership stay typed.
2. I10: the native block trait has owned sector values, without fd/errno/ioctl.
   Composition remains responsible for choosing its virtio implementation.
3. I7: renderer/scene code and retained Image rules are unchanged in this delta.
   The generic realm alias roots a Document and uses upstream callback preparation
   (`Embedding.cpp:224`); it adds no custom checkpoint or rendering algorithm.
4. I4/I6/I9: PCI/firmware handoff remains explicit, and the block driver has no
   QEMU dependency. Qualification currently covers virtio plus models, not a
   second hardware implementation. Audit found the new trait crate lacked its
   SPEC document and the common virtio map omitted block; both are now recorded.
5. Hot paths: block writes copy512 bytes to DMA; reads copy512 acquired bytes
   into owned completion storage. Host file transfer follows normal application
   HTTP. No zero-copy or Linux-relative performance claim follows.
6. I3: malformed completion/timeout permanently quarantines the driver. This
   qualifies failure retention, not recovery/restart of arbitrary native
   components or power-loss durable storage.
7. I11: no existing unsafe ceiling grows in this range. New production block
   modules forbid/contain zero unsafe; the model Transport has one explicitly
   registered unsafe implementation. ADR0131 explains the retained-DMA contract.
8. HACKS has no expiry entries; this does not imply all architectural milestones
   are complete. Five block cases and their observation controls are explicitly
   finite test features, not default behavior or synthetic device successes.
9. Removing board-specific launch/exit glue would still require another board's
   PCI/interrupt/DMA implementation. This review does not establish a new board
   or general hardware conformance. Existing native PCI capability structure is
   preserved rather than adopting a Linux device/file interface.
10. The important continuing structural constraint is one native Registry and
    one system Interaction service across views. Neither web chrome nor apps may
    grow a second identity/session authority to work around current defects.

## Evidence and remaining acceptance

Independent ARM checks and five actual guest disk/image/source replays are
recorded in ADR0131 and ignored
`target/parallel-arm-integration/block-profile-review/`. The source policy passes;
frozen browser/dependency archives and mlibc inputs do not change in this delta.
No new blocking native architecture drift was found in this source sample.

Full desktop acceptance remains blocked by concrete functional gates: all live
app viewports must follow output changes; four usable app views must share host
event delivery without starving ordinary requests; normal text-editor readiness
must work without the diagnostic interval. Per-view Interaction, browser
lifecycle, combined video and picker/export still need their own guest evidence.
The CPU-video source-port question remains undecided; this audit authorizes no
archive replacement or link wrapper. These limits are not waived by source lint,
the successful clipboard toolbar path or the bounded block diagnostic.
