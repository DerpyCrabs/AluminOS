# Native text runtime review — 2026-10-26

Verdict: **accept the scoped actual x86_64 two-editor native text guest: system acute composition, shared clipboard transfer, embedded-font rendering, and explicit owned heap growth.** No runtime blocker found in this evidence. **Native Ladybird HTTPS remains open.** This is neither browser/network acceptance nor approval of subsequent source changes.

Independent review performed through read-only local evidence inspection, remote Spark2 source/image hashing and reading, and viewing all three actual captured images. Only this audit was written. No builds, tests, VMs, agents, or implementation changes were run by this reviewer. Existing checker results were inspected, not rerun; image decoding, pixel equality and hashes were evidence inspection.

## Evidence locations and identity

For the references below:

- `L` = `target/remote-evidence/spark-2/text-wordscan.ietpyV`.
- `R` = `L/logs/run-1793043951566679756-2390680`.
- `G` = `R/x86_64-text-1793043965532844337-2390680`.
- `S` = the frozen remote source on `spark-2`, `/home/crab/Projects/AluminOS-runs/text-wordscan.ietpyV/target/xtask/logs/run-1793043951566679756-2390680/source`. All source line references below mean **S**, not the moving checkout.
- `F` = `target/remote-evidence/spark-2/text-runtime.JoUQfI/logs/run-1793043238295450094-2241610/x86_64-text-1793043251298270448-2241610` (retained failure).

`L/guest.log:8` records `xtask test --target x86_64 --case text`; line 1921 records the release x86_64-unknown-none kernel build from S with `--locked --features test-text` and its private build directory; line 2523 records completion, and line 2550 records the case pass. `L/process-result.txt:1` is 0; `R/host-result.txt:1` is `Ok(())`. The reviewer did not execute these commands.

Independently hashed all **1,210** files listed by the frozen source manifest against remote S: zero missing or mismatching entries. Local invocation and case manifests are byte-identical and match remote SHA-256 `cc375a329b905ee1237020ff8f0e35f48b987b71f37b3a2088b802d1a2be723d`, recorded in `G/provenance.txt:42`. Lines 4–14 identify nightly-2026-10-26, rustc 76456a688, LLVM 23.1.4 and the aarch64 host; that host architecture is not an ARM guest result. Line 41 records executing xtask hash `bfe196fde37dab7afed121e253e4cd29813d73b14ad808036313a41058e87031` (recorded provenance, not a newly hashed live process).

Independently rehashed remote `R/build/x86_64/text/fat` artifacts; all four match `G/image.sha256:1–4`:

```text
4f32e643a2ac2d4ebd8ce9efabe365f604cf6dacc035866a317a48474a61b423  kernel
3efda74a50cd1ea551c1da7307454664ff3624c82fb6ee7ca58cea8c2ba3470d  limine.conf
290c29390d4c5081b780095aceaf54eb33575d2bbf0ce045de1940cc6d8f1ee1  launch-contract
8a7214bfd8b9a044b780f1e71b2752dc12ecc25c06b9cf39ac6a0a341c802282  EFI/BOOT/BOOTX64.EFI
```

Remote QEMU executable and ROM-manifest hashes also match their retained hash files: `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d` and `ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`. This is consistency of retained provenance, not an independent reproducible build or exhaustive firmware re-audit.

`G/command.txt:1` boots that run's read-only FAT with pc-q35-8.2, TCG, Nehalem-v1, 512M, one CPU, OVMF, modern virtio keyboard/tablet and `-nic none`. Frozen `xtask/src/main.rs:94–144` builds from its root, verifies the snapshot after compilation, then copies the kernel; lines 223–245 retain provenance and image identities. Frozen `xtask/src/main.rs:165` and `board/qemu-q35/launch-contract.txt:1` use **v2**. Current `xtask/src/main.rs` does not match its executed hash `0f78fee2526cc00b9c237a1eb65e8d921171a6daf8cef378c7b0c0424de043e1`; future v3/HTTPS work is expressly outside this verdict.

## Ordered runtime and independently viewed scanouts

`G/serial.log:63–70` records two claimed devices/four queues, font load completion, two editors ready, acute preedit with actual source `caf`, actual source and destination `café`, display ready, then TEST PASS. `G/qmp.jsonl:9–10` captures/acknowledges baseline before any input; lines 11–36 contain actions 0–12 with matching ACKs; lines 37–38 capture/acknowledge preedit before the `e` commit; lines 39–68 contain actions 13–27 and matching ACKs (commit, Ctrl+A/C, destination click, Ctrl+V and releases). Lines 69–70 capture/acknowledge final; lines 71–73 request quit, receive non-guest `host-qmp-quit` shutdown and acknowledge quit. There are exactly 28 action commands and matching successful ACKs, in order, without an intervening action overtaking its ACK.

The separate serial and QMP files are not a common timestamped trace. Their cross-stream ordering is supported by the executed pump: `xtask/src/qmp.rs:376–478` gates markers/actions, checks each acknowledged capture, stops at 13 actions for preedit, and requires all 28 ACKs plus ordered completion before final capture/quit. `xtask/src/text.rs:18–70` validates ordered markers and the three accepted phases. `G/result.txt:3–9` confirms exit 0, no timeout, accepted shutdown lifecycle, acknowledged quit, 28 ACKs, all three phase checks true, and `Ok(Pass)`. Each `G/text-*-check.txt:1` records its existing checker success and explicitly says it is not glyph-exact.

Viewed `G/text-baseline.png`, `text-preedit.png`, and `display.png` independently. Baseline has two empty overlapping editor bodies. Preedit has the source raised, `caf` followed by the acute mark with a blue underline and caret; destination stays empty. Final has selected `café` in the source, the destination raised with `café` and a black caret, and the pointer at the destination click. No discrepancy with the serial scenario was visible.

Decoded each original PPM and corresponding PNG: all are 1024×768 and each PNG's RGB pixels exactly equal its PPM. Independently calculated PPM hashes match the respective retained `.sha256:1` files:

```text
ca1eba5d5bc04536797bc065476603022e3e4a6f26e43401d3e735996eedbcba  text-baseline.ppm
8c68717417499ccecc4453ff4cb7d4d3d97ac809ce85c06d0017082878ec8d08  text-preedit.ppm
77d9573301f5c6da02eb96ae77ac3af5ad681fe099603282e3212f3c1d4c6b24  display.ppm
```

These are actual acknowledged run captures, not synthetic checker fixtures. Exact document content is corroborated by source and serial, rather than inferred solely from ink. Frozen `kernel/src/text_guest.rs:22–41` starts distinct empty editors and requires both real documents equal `café`, observed preedit, destination focus, cleared modifiers and no residual composition. Lines 43–65 route focus and native events through one TextInput and shared Interaction; lines 126–128 print the actual documents only after completion. Its hash `3a2fb4c30bb9ae0c1cc7f3a33ee0bf442193c8e9b749b413651d79676a07272f` matches the prior native-text source approval. Font, growth bridge, text harness, QMP and pixel checker hashes likewise match their prior source approvals.

## Heap/font and retained failure

`G/serial.log:52` proves the executed growth marker: capacity **41,943,040 bytes (40 MiB)**, addition **33,554,432 bytes (32 MiB)**. Lines 64–65 show heap-used **565,472 → 22,724,720 bytes**, followed by successful rendering/input. The latter marker follows State construction, including its framebuffer (`kernel/src/text_guest.rs:26–27,114–117`); it is not a font-only allocation measurement or a peak. The prior roughly 19-million-byte host font measurement must not be relabeled as a precise guest font-only measurement.

Ownership is supported by frozen source plus the prior heap/font audit: `kernel/src/main.rs:390–400` acquires and retains the real FrameOwner, splits authentic Frames, then grows while the sole bootstrap CPU is masked before Runtime/Host. `kernel/src/heap_growth.rs:43–60` acquires Pages, derives backing from their mutable borrow, publishes prepared metadata and permanently retains the actual Pages owner. This establishes the intended owning path behind the runtime capacity marker; a serial number alone cannot prove ownership. Masked font/state construction and event/render allocation are at `kernel/src/text_guest.rs:109–124`.

Frozen heap hash is `ff8ac0c9e2916e2aa95f22034380bfc79fdee6e7b81475f3c2ef0697376d47ed`; its word-scan implementation at `kernel/src/heap.rs:239–297` is the correction covered by `audits/2026-10-26-heap-scan-source.md`. Retained host logs `tests/heap/evidence/scan/plain-before-benchmark.log:24–25` and `plain-after-benchmark.log:25–26` show 97,295 → 696 ms with the same allocation/glyph counts and zero after drop. These are host measurements, not guest parse timings.

The original run remains a **failure**: `F/result.txt:3–9` records no exit code, timeout=true, no shutdown/quit, zero action ACKs and no accepted captures. `F/serial.log:52,64` reached heap growth and FONT begin, then ended without FONT loaded or TEXT ready. The supplied 120-second timeout is consistent with the executed harness default (`xtask/src/main.rs:653`); this review does not invent a measured parse duration from untimestamped serial. The corrected run completes the previously blocked path; it does not erase or retroactively pass the first run.

## Finite acceptance boundary

Acceptance covers this one x86 TCG guest, trusted embedded font, fixed two-editor acute-composition/copy/paste sequence, three scanout states, explicit 32 MiB owned growth, and reviewed sole-CPU/masked allocator contract. It does not establish general IME coverage, shaping/bidi/grapheme editing, arbitrary fonts, universal memory bounds, automatic OOM growth, SMP/reentrancy safety, persistence, endurance or hardware coverage. No new ARM guest claim follows. No browser, Ladybird, TLS, HTTPS, native networking or later launch-contract acceptance follows; the goal remains open.
