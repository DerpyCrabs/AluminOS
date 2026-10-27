# Native input and retained windows — focused source review

2026-10-26. **No additional consequential source defect found in the reviewed core, adapter, admission transaction or window policy. Actual native keyboard/pointer desktop operation on either target remains unaccepted.** Firmware-enabled BME still blocks the first Device claim. This review does not approve a firmware handoff design or infer successful PCI/DMA execution from models or ELF links.

## Scope and current state

Read ADR0033/35/36, the closest existing Device/Domain/buffer and Scene operations, the new `drivers/virtio`, `drivers/input`, `kernel/src/input_device.rs`, Domain additions, admission fixture patch, `ui/desktop`, and `Scene::raise`. Parent workspace/layer/CI/lock changes are acknowledged; unrelated scheduler work is excluded. Only this audit was written. No source edits, tests, builds, VMs, agents or commits; Spark3 was accessed only to read retained desktop logs and hashes. No Spark1 access.

The admission patch was initially staged. During review the parent reported its exact merge after the diagnostic owner's freeze. Reinspection confirms `pci_device.rs:157`, `:234`, `:237` and `acpi_host.rs:1092` contain the reviewed helper and identity/Host methods. The compact ClaimStage diagnostics leave the original denial intact. The patch's unmerged status is therefore **not** a remaining finding. ADR0035's staged wording describes the earlier evidence boundary.

## Consequential blockers to the requested outcome

1. **Existing firmware ownership blocker remains.** `kernel/src/acpi_host.rs:859` rejects command BME before Device admission; `:970` identifies the failure as `BusMasterEnabled`, before permanent claim insertion/BAR sizing. The merged `device_enable_bus_master` at `:1092` requires an already healthy claim and calls the same `dma_off` gate. `kernel/src/pci_device.rs:157` additionally requires command low bits exactly memory-only (`2`). Thus this patch cannot admit the firmware-enabled requester and does not relax the check. Clearing BME alone would not prove prior firmware DMA quiescence or authorize page reuse. Handoff design remains separate and unapproved here.
2. **End-to-end integration and execution remain outstanding.** At this review's final source snapshot, `kernel/src/main.rs:14` still selects the existing desktop module, `:420` draws it, and no `mod input_device` or native input polling call is present. `ui/desktop/src/lib.rs:209` consumes pointer batches but deliberately ignores keyboard events at `:245`; its focus accessor (`:122`) is not focused text/key delivery. Connect actual claimed keyboard/tablet sources, polling, interaction/focused frontend dispatch and framebuffer redraw before claiming the requested desktop outcome. Register the adapter's exact unsafe ceiling (4) and its safe test files (0 each) when integrating: those entries are currently absent from `unsafe_budget.toml`. These are integration gates, not reasons to redesign the reviewed libraries.

## Ownership, ordering and admission assessment

- `input_device.rs:149–173` authenticates Host identity before allocation, leaks the actual Device and admitted Domain, and retains bounded BAR owners with ManuallyDrop. Forgetting a borrowed wrapper is not used to extend backing lifetimes. Initialization and queue allocation mask interrupts through the authenticated Host; no Host state borrow crosses callback allocation. This retains the existing sole boot-thread contract, not an SMP capability.
- `input_device.rs:250–274` validates Layout, obtains actual Frames Pages, maps through the admitted Domain, zeros the complete allocation and publishes before exposing its DMA address. Publication is wrapped immediately; later bounds errors retain storage. Unpublished mapping failure can release Pages. `dma.rs:154–160` binds the Domain to the exact Device by pointer identity and forwards enabling through that Device; numeric requester equality cannot substitute.
- The merged Host operation authenticates its FunctionToken through the healthy mapped claim, rechecks DMA translation gates and BAR retention, then performs a verified command transaction. The bounded conventional capability walk rejects loops and enabled MSI/MSI-X. It enables BME with memory decode retained and INTx disabled. Failure after entering the transaction marks the claim unhealthy and calls verified decode quarantine; failed quarantine poisons the shared Host. Early read/precondition failures precede mutation. This is an admitted enable operation, not proof of delivered DMA.
- `queue.rs:58–81`, `pci.rs:42–43` and the adapter wrap owners before fallible validation. Partial queue submission is permanently poisoned (`queue.rs:134–151`). Driver failure uses FAILED only diagnostically; it does not free hardware-visible memory. NativeInput exposes neither queue owners nor reclamation.
- Submission writes payload/descriptors/ring entry, performs publication ordering, then stores avail.idx (`queue.rs:140–151`). Queue enable and MMIO notification follow `before_doorbell` (`input.rs:116–122`, `:257–259`, `:355–357`). Completion reads used.idx and acquires before ID/length/payload (`queue.rs:168–196`). Outstanding distance, live ID and write-length checks guard reuse; read-only status completions require zero written length. CPU payload access rejects live descriptors. Index wrapping and out-of-order completions are modeled explicitly.
- The native U32 adapter validates the entire scalar before either ordered U16 access (`input_device.rs:30–57`). It relies on protocol ownership, not atomic U32 semantics. DeviceBuffer uses volatile LE accesses. ARM uses `dmb oshst`, `dmb oshld`, `dsb sy`; x86 uses `mfence`, with compiler memory clobbers. Model ordering assertions cannot establish these barriers' execution in a guest, but the source hooks use hardware barriers, not compiler-only fences.
- Descriptor reuse is distinct from freeing the ring allocation. `input.rs:274–303` requires completed reset plus a narrowly unsafe platform/exclusivity proof to extract owners; timeout returns the driver and dropping the proof retains allocations. `dma.rs:296–304` requires quiescence of every byte before reclaim. No completion, FAILED bit, interrupt suppression or timeout is treated as allocation-wide quiescence.

## Capabilities and input/window behavior

`pci.rs:42–127` validates modern virtio-input identity, finite capability traversal, required BAR-backed extents/alignment, selected-region overlap and notification bounds. Initialization resets finitely, negotiates only VERSION_1, checks FEATURES_OK and DRIVER_OK, and configures both split queues. No ACCESS_PLATFORM, indirect/packed ring or interrupt-delivery support is claimed. This remains limited to the admitted coherent board path.

`input.rs:38–81` reads advertised key/LED/absolute capabilities with generation consistency and validates signed bounds. It advertises an absolute pointer only with both axes. Translation preserves press/release/repeat and ignores unsupported codes; normalized coordinates are bounded. `:152–181` discards lost/overflowed reports through the next SYN_REPORT and clears held state; `:224–269` makes malformed completions/config changes fatal and invalidates the consumer. LED failure defers loss notification to the next poll (`:314–316`, `:359–362`); integration must continue polling or explicitly clear consumers when removing a failed source. These are invalidation semantics, not a query/reconstruction of physically held keys.

Desktop batches coalesce axes before button transitions and at report end (`ui/desktop/src/lib.rs:209–250`). Loss clears axes, capture and primary state and hides the cursor; both fresh axes are required before showing it. Release cancels capture, body clicks cannot initiate dragging, and primary title presses focus/raise the topmost hit window. Removal clears affected focus/capture. Dragging clamps title reachability; final origin validation rejects windows starting outside the output (`:70–80`). No stale-coordinate drag defect was found in these paths. Focus remaining selected on loss is distinct from retaining held keys; keyboard consumer state is a separate integration responsibility.

`ui/scene/src/lib.rs:146` rotates only the selected sibling suffix. Existing IDs, parent links and child subtrees remain intact, matching existing insertion/render order. Desktop rotates its hit-test order correspondingly and raises the cursor last. The safe window policy does not claim application authorization, resize, multi-output, IME or keyboard dispatch.

## Retained evidence and its limits

- `drivers/virtio/evidence/green.txt`: 10 device-model and 6 queue-model tests pass, including partial initialization retention, corruption, ownership, wrap, loss and LED failure. `targets.txt` records both freestanding library targets. Current four virtio source hashes and input source hash match `environment.txt`.
- `tests/input-device/evidence/green.log`: six scalar/capability adapter tests. `admission-green.log`: three modeled configuration transaction tests. The sensitivity red/green logs cover ordered halves and BME readback; these do not exercise actual Host/MMIO/Frames. Current adapter and DMA hashes match `sha256.txt`.
- `arm-link.log:431` and `x86-link.log:423` record complete isolated fixture links; symbol listings retain initialize/poll/LED paths and undefined-symbol listings are empty. The fixture script deliberately adds module/function-pointer retention and applies the admission proposal. These are type/lifetime/code-generation evidence, not executed native input. Fixture Host/Device hashes predate the parent's compact diagnostics; they are not hashes of today's entire integrated kernel.
- Read-only Spark3 inspection of `/home/crab/Projects/AluminOS-runs/input-workspace.mtWXVX09/{desktop-final.log,desktop-arm.log,desktop-x86.log}` confirms three final desktop tests and both library builds. Remote desktop source, tests and Scene hashes equal local bytes. The tests assert actual CPU-rendered overlap pixels after raise/drag; this is host rendering, not guest scanout.
- Saved ARM `target/remote-evidence/spark-3/device-focused.Ekgnz1tU/logs/run-1793038527894487658-1749955/aarch64-display-1793038539960296896-1749955/serial.log:33` and x86 `target/remote-evidence/spark-2/device-focused.1EljqfED/logs/run-1793038526902295234-1360819/x86_64-display-1793038538711707225-1360819/serial.log:58` both record `Device(Claim { stage: BusMasterEnabled, source: Denied })`. Both result files are errors with no checked screenshot or acknowledged host quit. ARM's exit 0 does not make its rejected shutdown a pass. No actual Device/Domain/DMA or keyboard/pointer success follows from these runs. The separate x86 missing-serial diagnosis is outside this review.

No further run was needed to establish these source conclusions. Future acceptance requires genuine native keyboard and pointer execution, focused delivery/drag/release behavior and visible redraw on **both** targets after the ownership blocker and runtime wiring are resolved.

## Exact unsafe ceilings

Counts are code keywords, excluding comments/literals; these are per-file exact ceilings, not reserves or a newly executed policy pass.

| File | Count / reviewed ceiling |
| --- | --- |
| `drivers/virtio/src/lib.rs` | 2 / 2 |
| `drivers/virtio/src/queue.rs` | 1 / 1 |
| `drivers/virtio/src/pci.rs` | 1 / 1 |
| `drivers/virtio/src/input.rs` | 2 / 2 |
| `drivers/virtio/tests/queue.rs` | 1 / 1 |
| `drivers/virtio/tests/device.rs` | 1 / 1 |
| `drivers/virtio/tests/support/mod.rs` | 2 / 2 |
| `kernel/src/input_device.rs` | 4 / 4 (budget entry pending) |
| `kernel/src/dma.rs` | 7 / 7; Domain additions +0 |
| `kernel/src/pci_device.rs` | 0 / 0; admission additions +0 |
| `kernel/src/acpi_host.rs` | 34 / 34; admission additions +0 |
| `arch/aarch64/dma.rs`, `arch/x86_64/dma.rs` | 3 / 3 each, unchanged |
| `drivers/input/src/lib.rs`, `ui/desktop/src/lib.rs`, `ui/desktop/tests/windows.rs`, `ui/scene/src/lib.rs` | 0 / 0 each |
| `tests/input-device/queue_adapter.rs`, `tests/input-device/admission.rs` | 0 / 0 each (budget entries pending) |

## Source anchors

| File | SHA-256 |
| --- | --- |
| `kernel/src/input_device.rs` | `cf78576746d8c65455b66372c4ea802ff1ccc94e77b77f35cc1292dc895d689c` |
| `kernel/src/dma.rs` | `2cd349763753929ff1364ca9f885c284fcd8c6283ab0b790ee62751144d24152` |
| `kernel/src/pci_device.rs` after merge | `da284275119f2357bf48b1d1261d5e9b3a193ea2fd34addf94436f0ec43060b0` |
| `kernel/src/acpi_host.rs` after merge | `46274ca33087f2bcadad2fc67767700ccebf8447870164bf27a780b4df259f71` |
| `tests/input-device/evidence/admission-fixture.patch` | `6d20b887eddbb8f51795201e1dceaccf64a816e26d88199f8e76884dc45c7755` |
| `ui/desktop/src/lib.rs` | `d95077dc3d362077820ff67bbd3888fd2e231b1b38b5267497c4944d63e99f39` |
| `ui/desktop/tests/windows.rs` | `bb927df5aad2c29ad96ebaf37c1405b4d2a20f805bc403c68fcad2bd88710d12` |
| `ui/scene/src/lib.rs` | `7850aeb8d2dad48d3af1671e747d9a9a02a3ada6d66136c631313ae7b6e67941` |

Virtio/input source anchors are the matching entries in `drivers/virtio/evidence/environment.txt`; adapter/DMA anchors also match `tests/input-device/evidence/sha256.txt`. This report assesses the exact merged admission behavior, not any subsequent handoff implementation.
