# Text, immutable bitmap and passive network source review — 2026-10-26

Disposition: **approved at source level for the scoped changes and exact unsafe ceilings below; no concrete implementation blocker found.** Includes the final desktop bitmap consumer and the two narrow scheduler/context test deltas. This closes the independent source-review prerequisite, not whole-project policy verification or runtime acceptance.

Only this audit was written. No builds, tests, policy-checker runs, VMs, agents, implementation edits or policy edits were performed. Read-only Spark2/3 evidence inspection and local source/hash/token analysis were used. Font work (`ui/font`) is excluded. No network DMA admission, guest, browser, font, HTTPS or ARM target acceptance follows. Network remains a passive generic core requiring a separately reviewed native admission/adapter path.

## Text and existing input compatibility

Read ADR0040, ui/text source/tests/README, the actual Interaction implementation, and native input translation. The controller takes the caller's shared `&mut Interaction`; it creates neither an app IME nor a separate clipboard. Native key labels/modifiers map to the existing service API. Owned edits are applied synchronously in order; clipboard requests snapshot actual selected UTF-8 bytes and immediately call the same service. No-selection copy/cut preserve clipboard contents. Paste errors preserve pending composition, and cut/paste cancellation precedes document replacement.

Editor positions remain scalar byte boundaries: construction starts at text end, select checks both boundaries, navigation computes actual scalar boundaries, and replacement updates anchor/caret together. Preedit retains its replacement range separately from document text. Focus changes clear the supplied old editor and acquire a fresh service session. Stale operations detach before document mutation. Out-of-band focus changes require the documented next operation for cleanup; owners must retain one Interaction and supply the real old editor for immediate cleanup. This is consistent with the existing direct owned-action contract, not a security-token or FFI guarantee.

Seat modifiers survive focus changes, both sides are tracked independently, repeat does not toggle Caps Lock, and Resynchronize resets seat assumptions and cancels focused composition. Enter/Tab go through service commit before caller submission/traversal. Pointer hit testing and scalar positioning remain owner policy. Tests use actual Event sequences and real Interaction across two editors, not precomputed text outcomes.

## Retained images and final desktop consumer

Read ADR0042 and the scene implementation/test delta. `Frame::freeze` consumes the owned Vec, validates visible RGB <= alpha, and moves it into a private `Arc<Frame>`. Construction already checks row/stride/length arithmetic; zero-width avoids zero-stride chunking, and zero-height is valid. Padding is retained but neither validated nor rendered. Image exposes shared bytes/geometry only, with no mutable Arc, thaw or foreign lifetime escape. Clone shares storage; replacement and subtree removal release the last owner.

Rendering uses source and destination strides independently, inherited/local/screen clipping and existing sibling traversal. Source coordinates advance with clipping; premultiplied RGB is not multiplied by alpha twice. Source-over channel sums stay within u8 because both source and accumulated destination satisfy RGB <= alpha. Tests assert exact pixels, padding, source immutability, Arc identity/counts and weak-reference disappearance after replacement/removal. The renderer API remains intact. Content/Node losing Copy is intentional; the existing mutation callers in kernel/src/desktop.rs and ui/desktop/src/lib.rs now clone before mutation.

The final desktop consumer retains the body NodeId in Window, inserts a body Group at local (0,36), and clips it to width by height-36. Existing validation requires height >= 36, so subtraction is valid and a title-only window has an empty body. `set_content` resolves an owned WindowId, clones its existing body node and changes only Content. Parent translation, body clip, title, sibling order and pointer policy survive replacement. Removed IDs fail lookup. The consumer test renders actual oversized red pixels, checks the title/body/right/bottom boundaries, replaces with a one-pixel green image, and verifies uncovered body pixels return to the window background. Existing input window tests remain applicable.

## Passive network and quarantine ownership

Read ADR0041, drivers/net, virtio net/pci, the shared queue and input ownership examples, and network tests/support. FrameRef validates 14–1514 CPU bytes; retained Frame copies them. Receive copies completed DMA bytes into bounded CPU storage before republishing and invoking the synchronous sink. No live DMA reference escapes. Header/stride use is consistent with ADR0041's modern 12-byte header and 1528-byte private stride: aligned U16 payload accesses handle odd tails without adding U8 QueueMemory support. TX descriptor length excludes padding; shared completion validation requires zero device-written TX length. RX validates used length, flags/gso_type and num_buffers. Poll work is bounded by budget and actual queue sizes; TX-first scheduling and potential RX starvation under insufficient budget are documented.

`Modern::discover` still selects Input, retaining identity 1af4:1052, 136-byte minimum config and VERSION_1-only negotiation. Network uses explicit closed Network selection, 1af4:1041, six config bytes and exactly VERSION_1+MAC. The added bounded device-config read does not expose a backend or reconstruct MMIO authority. Existing Transport/QueueMemory contracts and input reset-proof pattern remain in force.

Modern and SplitQueue retain their owners with ManuallyDrop, including discovery, allocation/configuration/notification failures and ordinary drop. Service errors stop further use. Shutdown failure returns the entire driver; successful shutdown yields a private proof whose unsafe extraction preserves the existing requester quiescence, permanent backing-owner, no-reenable and DeviceBuffer reclamation obligations. The two production unsafe sites are that extraction function and its forwarding block. Four test sites are two model trait implementations and two extraction calls after model reset; they establish host-model behavior only. The model's fabricated addresses do not become native admission evidence.

No reuse or widening of VerifiedInputHandoff was found in the inspected input admission path. ADR0041 correctly separates the firmware VirtioNetDxe historical-DMA problem from late driver reset. Source approval does not authorize binding this core to native network hardware before that separate prerequisite is satisfied.

## Narrow scheduler and context test deltas

Scheduler production lib and thread_smoke hashes still exactly match the prior native-thread audit. `join_destroys_retained_context_with_heap_mask` adds precisely three unsafe tokens: the unused foreign entry declaration, Scheduler::new and Task::foreign. The model installs an Exited slot and never switches or invokes the entry. Its actual retained RequiresMask owner has a destructor asserting positive Host mask depth, increments the shared drop counter, and is destroyed through production try_join. Assertions require the real join result, two drops (stack plus retained context) and restored depth zero. This checks destruction under the mask, not incidental slot metadata. It does not prove privileged switching or foreign entry execution.

The relocated initial-frame test is now inside arch/x86_64/context.rs under `cfg(all(test, target_arch = "x86_64"))`; generic tests/architecture/src/context_tests.rs retains only layout checks and the path import. The nested test remains discoverable through that imported module. It owns an aligned 4096-byte stack, calls initialize, and inspects saved alignment/argument/entry/TLS and FP defaults without switching, dereferencing synthetic TLS or executing privileged instructions. Removing the appended test module and trailing blank space reproduces the prior x86 production hash exactly. The relocation adds one test unsafe site to arch and removes one from generic tests; it changes no runtime source and requests no policy exception.

## Exact approved unsafe ceilings

Counts use the existing arch-check.py `code_only` lexer only, excluding comments/literals; the checker itself was not run. These ceilings have no spare allowance.

| File | Ceiling |
| --- | ---: |
| drivers/net/src/lib.rs | 0 |
| drivers/virtio/src/net.rs | 2 |
| drivers/virtio/tests/net.rs | 4 |
| drivers/virtio/src/pci.rs | 1 |
| ui/text/src/lib.rs | 0 |
| ui/text/tests/editor.rs | 0 |
| ui/scene/src/lib.rs | 0 |
| ui/scene/tests/scene.rs | 0 |
| ui/desktop/src/lib.rs | 0 |
| ui/desktop/tests/content.rs | 0 |
| kernel/scheduler/src/tests.rs | 12 |
| arch/x86_64/context.rs | 14 |
| tests/architecture/src/context_tests.rs | 0 |

Scheduler tests supersede the prior ceiling 9. Arch context is 13 production + 1 test; generic context tests supersede 1 with 0. Scheduler lib=22 and thread_smoke=9 remain covered by the prior unchanged-source approval. Registering these reviewed ceilings and obtaining an actual policy pass remain parent work; this audit does not assert that remaining policy failures are limited to these entries.

## Evidence inspected, without reruns

- Spark3 text.Onp2264J: final.log records all five focused editor tests passing; x86.log records successful library compilation. Source/test SHA-256 matches this checkout.
- Spark2 /tmp/aluminos-net-core.ZMBFtm: green.log records 10 input, 6 queue and 6 network tests passing; x86.log records successful library compilation. Network class/core/tests, PCI, shared queue and input source hashes match this checkout.
- Spark3 bitmap.Bz65z6O5/evidence/scene-host-tests.log: one ownership unit test and seven scene integration tests pass, including both new bitmap tests. Scene source/test hashes match. This is saved native host-model evidence (the log names aarch64-unknown-linux-gnu), not an ARM freestanding target or guest acceptance. The current scene README's claim that new tests were not executed is stale relative to this log and the parent's supplied evidence; it is not a source blocker.
- Spark2 threads.1iGKvB/content-red.log fails for missing set_content; content-green.log passes the real pixel consumer test and all three existing window tests. Desktop source/content-test hashes match.
- Saved kernel/scheduler/evidence/x86-red-join-mask.log fails in the retained destructor's mask assertion; x86-green-join-mask.log passes that same named test. Read as retained evidence, not rerun or privileged execution proof.

## Reviewed SHA-256 identities

```text
eec274e897c2512116e7743f2c6540ecd5103e0504375a34e3b2f732e4b5d6c5  drivers/net/src/lib.rs
6745fc1cf9b49f4fd0dfbf2466d4d07ff8f8a59be1b53e9d2f6a86d5c57964e0  drivers/virtio/src/net.rs
f311a3d9cf941715d1863bff618b2380072e22a7e7560637172abb94aad03660  drivers/virtio/tests/net.rs
bc9a692f0012ec1c22626d199da6e4e5839d728cfc37335a5f8975e58c5807cf  drivers/virtio/src/pci.rs
dfe4a077aad93eef8f17549bc88f4271d459049061a565cd04b803b20ee93a20  ui/text/src/lib.rs
dcaf7fd577e2ddb13332f1802dbc61f6e8c0de156e4b76ab107796ea55db008f  ui/text/tests/editor.rs
ddb62c50d5838d6140dc0e8a48188e42ce2567c4099f2ea95278dcacdebdfd38  ui/scene/src/lib.rs
e338385c2a42091d3964b7e6f19e2b13c29e8bdc71a4606161e42bd076f345b0  ui/scene/tests/scene.rs
d65de2635677fd600a00492ec29a6489e2aebfe697a56bd3db12e352637bd16b  ui/desktop/src/lib.rs
6ff3fee675f5db078228b396e30b2a8d84defdd403d612f819a6cb3ea9ce1281  ui/desktop/tests/content.rs
f37d84c37d793093ca53dd708892cf482bd494ea67cfab2f46ebb68b8de26ead  kernel/scheduler/src/tests.rs
9cd5931ebdd961bd1817e314a60d930b44309a629cffefb9cabe7ed0bf1a3125  arch/x86_64/context.rs
79411209b9e168d210dfaffe79118a2e8b5c9f20c153361981114ea4222e0623  tests/architecture/src/context_tests.rs
2eb9d2cac0d9a38c80b8747956383ec8c993ee481323224d5d41c30c8096e472  kernel/scheduler/src/lib.rs
c2b0341507f1a024c4be93291f9fc6c6414fbb6a6109b4194edf23d1133b1a47  kernel/src/thread_smoke.rs
```
