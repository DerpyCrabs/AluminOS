# Native device/DMA prerequisites — narrow second review

2026-10-26. **B1 closed at source level, supported by retained fault-fixture evidence. No new blocker in the reviewed Host frame split or 1 MiB bootstrap stack sizing change.** Corrected focused namespace/launch guests pass on both architectures. This is still **not Device claim, Domain admission, or device/DMA runtime acceptance**.

## Boundary

This supplements [the original review](2026-10-26-device-dma-source.md), whose comparison base remains `9f0b5750c2847131bc750f679603f0903d607e0a`. Its namespace, PCI ownership, BAR, DMA gates, board admission, buffer lifetime, ordering, DmaAddr and trusted-launch strengths and limitations remain in force; this does not restart or broaden that audit. Hash comparison against its source-anchor table initially found only the B1 implementation/fixture, `acpi_guest.rs`, and unsafe budget changed. The subsequently requested stack-size delta changes `main.rs` and appends ADR0017. Other original table anchors matched at that comparison boundary; subsequent parent evidence bookkeeping is outside the implementation delta reviewed here.

Only this report was written. No builds, tests, policy runs, VMs, reruns, implementation edits, agents, commits, or Spark1 access. Existing local evidence was read; Spark3 access was read-only inspection of `/tmp/aluminos-pci-device-VYvrcD3y/b1-*` and hashes of the retained fixture sources. ELF frame measurements below are parent-supplied retained-ELF observations, not disassembly independently reproduced here. Future actual device-smoke work is excluded. The reported in-progress negative-capacity feature builds are not accepted as completed evidence here.

## B1 closure

`kernel/src/pci_device.rs:26` now uses `checked_write` for final cleanup: a 16-bit command write of `command & !7`, followed by exact readback. Failed writes, failed reads and mismatched reads poison the shared Host. Successful cleanup never clears an earlier poison. Thus uncertainty about B's actual decode no longer relies solely on excluding its root windows from new claims.

Both post-mutation failure paths call this helper: failed function claim at `acpi_host.rs:1053`, and failed memory-enable transaction at `:1091`. Failed claims remain unhealthy and retained; memory-enable failure marks its existing claim unhealthy before cleanup. Neither path releases claims, BAR reservations, leases or mapping backing, and neither cleanup re-enables decode or bus mastering. Verified disabled decode permits the existing healthy A owner to continue; B remains quarantined even in that case.

`BootstrapHost::with` invokes the shared `require_healthy_host` at `acpi_host.rs:603`, before its operation closure. Inspection of the actual native paths confirms existing Device configuration reads, DMA preflight, memory enable, BAR acquisition, BAR release and MMIO access all enter this gate. Existing generic Host access also enters it. `Bar::access` routes to `device_access`; it exposes no raw pointer escape. Pure metadata operations (`root`, `address`, `len`, bounded subregion creation) need not revoke their inert values: subsequent hardware access still crosses the poisoned gate. This closes the specific live-A/failed-B counterexample.

Poison is a terminal assertion, not a recoverable per-owner error or hardware reset. Even dropping a top-level Bar encounters the gate. That is consistent with the accepted stop-and-retain bootstrap contract; it does not establish device quiescence, machine-check recovery, or hardware isolation. Sole-CPU admission, immutable configuration and no hotplug remain prerequisites.

The fixture at `tests/architecture/src/pci_device_tests.rs:267` borrows A's BAR before B cleanup and exercises successful disable, write error, read error and silently ignored write. It checks shared admission failure for uncertainty, continued admission for verified disable, retained A ownership/backing descriptors, and sticky poison. It tests the production cleanup and admission helpers with a modeled claim, **not an actual native Device/MMIO transaction**; inspection of native call routing supplies that remaining source argument.

Retained Spark3 `b1-red.txt` records the named regression failing on `cleanup fault 1` (0 passed, 1 failed, 95 filtered). `b1-green.txt` records all nine PCI device fixtures passing, including the regression (87 filtered). `b1-aarch64.txt` and `b1-x86_64.txt` record completed release compile-fixture builds; these are compile evidence only. The retained Host, PCI device and fixture source hashes equal the reviewed current hashes below. Logs establish recorded red/green outcomes; they are not an independently reconstructed historical red source tree.

## Frame split and stack allocation

`acpi_guest.rs:18–76` moves Host construction into private `#[inline(never)] unsafe fn install_host`, which returns the same leaked `&'static BootstrapHost`. Public `start` is also noninline and invokes the interpreter only after that helper returns. The permanent Active/Runtime transfers, leaked configuration arrays, Host installation, and error retention remain intact. The temporary ACPI borrow is not retained as a reference to the helper's stack. No construction local must survive the return.

Ordering is preserved: construct/leak Host, install it, enable interrupts, then start the interpreter, inventory and dispatch. Interrupt enabling remains at the same logical point under the same sole-CPU/retained-source contract. No new IRQ authority, callback dispatch, lock lifetime, owner duplication, reclamation, or retry is introduced. Returning from the helper ends the construction frame before interpreter callbacks and dynamic mapping; it does not itself bound the remaining nested stack.

The original retained x86 measurements were `main=0x321b8` and `start=0x40308`, each plus pushes: together 468,160 bytes, leaving only 56,128 bytes of 512 KiB before further frames. The split measurements are `main=0x321d8`, `start=0x1efe8`, and separate construction-only `install_host=0x29048`. Main plus interpreter plus the reported roughly 192 KiB mapper totals approximately 528,832 bytes, already 4,544 bytes over 512 KiB before pushes and intervening frames. Splitting construction therefore does not by itself repair the budget.

`main.rs:67` now requests exactly `1024 * 1024` bytes through the common Limine StackSizeRequest, covering both boards. ADR0017's appended decision records this finite bootstrap-chain rationale. The cost is an additional 512 KiB of retained bootstrap stack RAM per boot, or 128 additional 4 KiB pages. The cited partial chain leaves about 519,744 bytes within 1 MiB for other frames; that arithmetic is useful headroom, not an exhaustive worst-case proof of every AML/callback path. The change does not alter 4 KiB page geometry, mapping permissions, alias rules, FrameOwner eligibility, or ownership retention. Keeping construction out of the interpreter chain is still useful independently of increasing the allocation. Future component stacks require separate accounting.

The measurements support rejecting the 512 KiB allowance and accepting this bounded sizing change. Timeout location alone does not prove stack exhaustion or a trapped fault; the successful corrected runs below show focused recovery, not an independently trapped root cause.

## Retained runtime evidence and failures

All paths below are under local `target/remote-evidence/`; no guest was run for this review.

- Prior namespace runs `spark-3/namespace.ANxDYOZx` and `spark-2/namespace.8HQULPR3` retain aggregate `Ok(())` and display `Ok(Pass)`, exit 0, no timeout. Original acceptance remains limited to the absent-`_DMA` namespace path, with the source-manifest qualification in the first audit.
- Original launch ARM `spark-3/launch.3xi7pElh` passes. Original launch x86 `spark-2/launch.m5c8Q0Ow` **fails**: `exit=None`, `timeout=true`, no checked scanout/acknowledged quit, serial stops after `LAUNCH contract=verified`. Its aggregate host `Ok(())` must not override the failing display result. Both original launch aggregate manifests hash to `1ad157eb29b4f4da7727c97c7d540b5be0c0dc3228e3b1453a2d1f6858c204d6` and describe the pre-B1, pre-split sources.
- Split-only ARM `spark-3/host-frame.Jz8n8HZ0` passes; split-only x86 `spark-2/host-frame.TJvT5YYu` still records `exit=None`, `timeout=true`, no checked scanout/acknowledged quit. Its retained serial also stops after `LAUNCH contract=verified`. Both x86 failures remain part of the record.
- Corrected 1 MiB ARM: `spark-3/host-stack.TzByQfCB/logs/run-1793037466447979286-1535483/aarch64-display-1793037477926021613-1535483`.
- Corrected 1 MiB x86: `spark-2/host-stack.RtrBOyW4/logs/run-1793037464996213498-1157650/x86_64-display-1793037476998445270-1157650`.

Both corrected aggregate host results are `Ok(())`; both display results are `Ok(Pass)`, `exit=Some(0)`, `timeout=false`, screenshot checked and host quit acknowledged. Both serial logs contain verified LAUNCH, namespace/inventory completion, two modern input functions and TEST PASS. Namespace counts are roots=1, nodes=3, definitions=0, coherent=1 on ARM and coherent=0 on x86; the latter remains a summary count, not explicit `_CCA=false` evidence. Both corrected aggregate manifests hash to `96235025d394eb00b03211f7ff4200579eac079cce699b1f5580298daf596fcc`; their Host, PCI device, ACPI guest, main and unsafe-budget entries match the reviewed bytes. Their ADR0017 entry is the sizing-decision snapshot `ed438504dd6d7deac27200bca678da98d504a6f3249dd5c3a763275cbd305d22`; the parent subsequently appended the two passing run names and retained x86 timeout, without changing that decision.

These passes accept the focused launch-module/namespace path with the corrected stack request. They do not exercise a Device claim, Domain admission, real translated ancestor DMA windows, buffer publication/reclaim, or device DMA. The original trusted-harness/module provenance assumptions, executable pins, topology restrictions and absence of cryptographic attestation remain unchanged.

## Exact ceilings and delta anchors

Source inspection counts `acpi_guest.rs` at **5 / 5**: two unsafe function declarations and three operation blocks. The +3 accounts for the helper declaration, explicit helper-call block, and separate interpreter block. `acpi_host.rs` remains **34 / 34**, `pci_device.rs` and its fixture **0 / 0**, and main remains **28 / 28**; stack sizing adds no unsafe site. These are exact reviewed ceilings, not reserves or a claim of a newly run policy pass. All other original counts/ceilings remain in force.

| File | Reviewed SHA-256 |
| --- | --- |
| `kernel/src/acpi_host.rs` | `fd42472c536a150e35d3efa0c5e0113694f5e42cccfce13d539b21dff341e647` |
| `kernel/src/pci_device.rs` | `fa0dd2ca82d2e1c1b47ab3b2f86e5b3dfaeb477c1d3d04389e248591d0dfb9be` |
| `tests/architecture/src/pci_device_tests.rs` | `5ca1b945e86fc516101c84d6d7ad4502995edb673456dc18a20af045de541047` |
| `kernel/src/acpi_guest.rs` | `c4d29ab4264e9d10b2e8f1f74808141be823e1950b8d08a6ee2b3f20aa0c42b1` |
| `kernel/src/main.rs` | `47ce9bb8424405637cfbaca200367e9add229b90839060339a122703d009e802` |
| `unsafe_budget.toml` | `3c4d410dd03fb59ae66b9f441cfbe7900781a1c4529b14b7cc446761ead59a34` |
| `adr/0017-additive-mappings.md` | `28ddc363ee15b0df798e62126d5599df6bacc4d287c04ff8bf79cac382ab2237` |

Retained B1 log hashes: red `49d4ec5c645c3827f43dc9e44268faa496985af097dded05a42170cf01c01e33`; green `e3dec5b5f36d8bd215fbc523615068db6129236e1bbeeba189ffdc6b9a7cdaf4`; aarch64 compile `625ea515cfd8bfde8bac54adbc3f0e25113a1f8106ca4ecf7db7a163c8c1adb0`; x86_64 compile `773f9ef1b7f0c8f404a75f11fbf88deb22ecbd67ed2cde49e7e85cc245c49afd`.
