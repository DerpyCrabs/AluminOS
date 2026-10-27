# Native text first-guest source review — 2026-10-26

Verdict: **source approved for the first scoped x86 text guest, including the corrected caret color. No remaining implementation blocker found in the reviewed source.** This is permission to proceed to that verification stage, not guest acceptance, policy-pass certification, network/firmware acceptance, or whole-goal approval.

Only this audit was written. No builds, tests, policy checks, VMs, agents or implementation edits were performed. Read-only source inspection, hashes and the existing arch-check comment/string masking helper were used. The prior heap/font and text/bitmap source approvals remain the basis for those underlying implementations.

## Resolved finding and evidence boundary

The initial source drew the final destination caret in INK (20,24,32), while scripts/test-text.py required a solid two-pixel black (0,0,0) caret. The synthetic fixture used black and therefore concealed this integration mismatch. Parent corrected the actual renderer during this review: noncomposing caret is now opaque black; composing caret stays INK, as permitted by the preedit checker. I reread that change and the new host assertion requiring black destination pixels. This closes the source blocker. The host assertion checks black presence, while the guest checker additionally enforces the solid two-column geometry; neither is a glyph-exact oracle.

Parent reports the new black-caret assertion failed on old source and a focused green run is in progress. Its completion is not established by this audit. Parent also reports actual-controller/font missing-module RED then PASS on Spark3 text-guest.hZWV1h, and real x86 test-text compilation/linkage in text-integration.DnpVXD/text-build.log (11.88 s), before the caret-color correction. Those are supplied evidence statements, not independently inspected logs or reruns here. Root lock merging and policy registration remain parent work. No actual guest has run or been viewed in this review.

## Text state, focus, ownership and IRQ exclusion

Compared with the closest native input_guest and Desktop behavior. The guest owns one Desktop, two distinct Editors, one seat TextInput and one shared Interaction. Every event first updates desktop focus/stacking, then transfers the actual old/new editor session, then reaches TextInput. This ordering avoids routing the destination paste into the old editor. Destination click (700,310) lies outside the raised source (right edge 616); the former (500,310) would have hit the source. The clicks are in bodies, so no title drag occurs. Per-event desktop updates do not affect this fixed released-pointer scenario; this review does not claim general report-atomic dragging behavior.

Editors start empty. System-generated preedit must actually be observed with source document caf and acute preedit; there is no application-made composition or clipboard substitute. Ctrl+A/C takes the source's owned selected UTF-8 content through the same Interaction used for destination paste. Completion requires real source and destination strings equal café, destination focus, no residual preedit, observed composition, paste key release, primary release, clear modifiers and no invalid/resynchronization state. Result formatting reads those actual documents. This is materially stronger than an unconditional success label, though not a general event-trace verifier or editor test suite.

Font draw uses the real retained Font and a display string derived from document/preedit replacement boundaries. Selection, underline and caret use returned scalar metrics. Each owned Frame is frozen and installed through Desktop::set_content; retained image ownership and body clipping follow the prior approved consumer. Replacement/drop and temporary text/font allocations occur within the polling/render mask. State/font construction and initial presentation are separately masked; State is permanently retained. Errors unwind locals while their mask remains live. Outside those scopes, completion checks and serial formatting only borrow state. Native polling callbacks which can allocate edits/clipboard contents are inside the mask, unlike the nonallocating old input scenario.

The explicit 32 MiB grow call follows authentic FrameOwner resources.split(), before Runtime/Host construction and IRQ enabling. Its sole-CPU masked justification matches the prior heap approval. Font parsing happens only after successful growth: 40 MiB total published storage, with metadata overhead as documented by that approval. This is not a universal font-memory bound or SMP allocator approval.

## Harness and pixels

The shared QMP pump requires one matching acknowledgement at a time for 28 actual input-send-event commands. Baseline must pass before input. At 13 commands it blocks further input until ordered preedit serial evidence and the acknowledged preedit screenshot pass. The later commands commit é, copy, focus destination and paste; final capture requires all 28 ACKs and ordered result/display/pass markers. Existing capture files are removed, distinct artifact paths are required, and all three checker invocations are bounded. Failures abort rather than retry into another phase. Classification also requires clean exit, no timeout/rejected lifecycle, acknowledged host quit and the accepted shutdown lifecycle.

The checker uses strict 1024x768 P6 parsing, exact scene/cursor geometry outside bounded text rectangles, ink/decorations inside, raised-source preedit stacking and raised-destination final stacking. The corrected renderer now matches its caret palette. The oracle deliberately does NOT prove exact glyph raster or independently prove that ink spells café: serial establishes actual document content. Synthetic mocks establish harness behavior only. Parent must view all three actual guest artifacts — text-baseline.ppm, text-preedit.ppm and display.ppm — before runtime acceptance, and retain their hashes, QMP/serial logs and checker outcomes. No synthetic PPM may substitute for these captures.

## Shared virtio relocation and trust compatibility

input_device retains NativeInput/initialize and InputSource signatures, queue size 64, reset bound 100000, poll cap 256, capability/LED behavior and error mapping. The four unsafe sites now reside in virtio_device: Transport implementation, QueueMemory implementation and the two volatile U16 forwarding blocks. Shared prepare checks Host identity, retains the real Device and admitted Domain permanently, obtains genuine exclusive BARs, rejects live MSI/MSI-X and only then enables memory decode. Allocation keeps authentic Pages/Domain/DeviceBuffer ownership, zeroes before publication, validates layout/address bounds, and retains published buffers even on rejection. Whole-scalar checks precede the two-half U32 accesses; ownership and publish/acquire/doorbell barriers remain. No raw address or public backend escape was introduced.

Actual text input still comes from acpi_guest's exact 1af4:1052 inventory filtering, genuine inventory/Host claim and VerifiedInputHandoff. Modern::discover still selects Input, preserving its exact identity and input-specific config requirements. FirmwareHandoff is a closed Input/Network enum borrowing distinct proof types; Host authenticates the selected exact ID before mapping/config access. Live identity, class/header/subsystem/BAR rechecks, authenticated PCI_CFG window, initial idle status, bounded reset and token-bound receipt remain. BME clear follows reset proof, ordinary claim still requires DMA off, and post-mutation failures retain/quarantine or poison ownership.

VerifiedNetworkHandoff has a private unit field and current v2 capture never constructs it. The unused net_device adapter cannot mint it; an input proof cannot authorize network handoff. No new network proof activation or firmware premise is accepted here, and future v3 premises are outside scope.

The packet_adapter test's one unsafe site is its QueueMemory implementation over the existing single-threaded Rc/RefCell-backed model. It delegates bounded scalar access to the actual shared helpers and forwards publication/acquisition/barrier behavior. The real SplitQueue test rejects buffer access while submitted, models completion, excludes odd-tail padding from descriptor length and verifies retention on drop. This is host-model ownership evidence only. Contrary to the parent's shorthand, this file contains no unsafe quiesced-parts extraction call; the approved ceiling covers the implementation actually present, not a future extraction.

## Exact source ceilings

Independently counted unsafe tokens excluding comments/literals, without executing the policy checker. No spare allowance. Main's increment is the reviewed heap grow call; Host remains 36 and PCI/input handoff remain zero. All text harness Rust files remain zero. Python checker has no Rust unsafe budget. Prior font/heap ceilings remain as approved in audits/2026-10-26-heap-font-source.md.

| File | Exact ceiling |
| --- | ---: |
| `kernel/src/main.rs` | 30 |
| `kernel/src/text_guest.rs` | 0 |
| `kernel/src/input_device.rs` | 0 |
| `kernel/src/virtio_device.rs` | 4 |
| `kernel/src/net_device.rs` | 0 |
| `kernel/src/acpi_host.rs` | 36 |
| `kernel/src/pci_device.rs` | 0 |
| `kernel/src/input_handoff.rs` | 0 |
| `kernel/src/boot_launch.rs` | 2 |
| `xtask/src/text.rs` | 0 |
| `xtask/src/qmp.rs` | 0 |
| `xtask/src/main.rs` | 0 |
| `xtask/tests/text.rs` | 0 |
| `tests/text-guest/src/lib.rs` | 0 |
| `tests/net-device/handoff.rs` | 0 |
| `tests/net-device/packet_adapter.rs` | 1 |

At initial inspection policy still had main=29 and input_device=4, and lacked shared/new registrations. Parent subsequently reports only expected registration failures; this review does not certify that report or the final policy state. Register the exact reviewed counts and obtain the normal policy result before claiming that gate complete.

## Reviewed source identities

Hashes below identify the corrected source snapshot; lockfile synchronization and subsequent edits must not be inferred from earlier build success.

```text
6c73a8c89943e69705faf7f4df67c99a19eabaa4a52bee92917599ef28c4cce8  kernel/src/main.rs
3a2fb4c30bb9ae0c1cc7f3a33ee0bf442193c8e9b749b413651d79676a07272f  kernel/src/text_guest.rs
7ad102c1f92cbcfeba2c375c6179c3ec4883095aed618275ee0c0444a374af62  kernel/src/input_device.rs
8f9c53d2e67c6f278c40e72f75f92e7a5906cd5bc140f908aca19811f67fe006  kernel/src/virtio_device.rs
9f749c1aaa1d3322dc766997e942bd37a33c63109d30ddedc3397cafa4a95769  kernel/src/net_device.rs
3cd9b28a2762153e34b5142e5267dd2b4becde40836f35293fd421ccbbc244d3  kernel/src/acpi_host.rs
82b2b04759530b5ebba546d19bc91f0717970fb3fe142a8841b7cc16da95f4fe  kernel/src/pci_device.rs
e8e742e086e0c827885cbb2f7bdc8d5613bf021c22541c3617fc93e28d82f32c  kernel/src/input_handoff.rs
02b032b44a05ed31eb7b4b9709be2314addcd3aa33c3c12af9b9be30859f546d  kernel/src/boot_launch.rs
4cf1a32e09e534174830284d2ec47286d011011a3ba94731adb3727a95d0ab63  xtask/src/text.rs
298ff026607f3c26c52c350dea2b2ebec308b1783291b70bd678221c40389062  xtask/src/qmp.rs
0f78fee2526cc00b9c237a1eb65e8d921171a6daf8cef378c7b0c0424de043e1  xtask/src/main.rs
c302479b6b7bc471202f6dba9b26b0077980130381766bc6b2cdabf0e010775b  xtask/tests/text.rs
dbabfc711055118efcbc0f14b0c8ebe92dcb7e3a447a88d00ae380fdb1d2c5c0  tests/text-guest/src/lib.rs
efcf7baa0361666b2b273c7cc80c34c8a5de7849976c67e8716d609b12360c27  tests/net-device/handoff.rs
5adf4536f4d839c072aa01f4b8f03cce83b41b899877ff1870ff73e674ad9fa2  tests/net-device/packet_adapter.rs
8ef7d74ea057e702db2132b1b6c74e686f1a56d63514aa4fdb8e2efdfd492d6c  scripts/test-text.py
```
