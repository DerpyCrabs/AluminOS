# Timer integration source review — 2026-10-26

Disposition: **conditional source approval for the bounded timer guest experiment; no concrete blocker found in this scope. No guest, activation, or production-runtime acceptance.**

Reviewed both `irq_boot.rs` modules, their five host-test sources, appended `INTERRUPTS.md` contracts, current main wiring, timer evidence script and xtask invocation, module/workspace/dependency/layer/unsafe-policy integration. The low-level platform/IRQ/timer approvals remain those in [the original audit](2026-10-26-interrupt-source.md) and [B1 re-review](2026-10-26-interrupt-source-r2.md); their reviewed source hashes still match. Firmware is the frozen `fc2dc8e` version in the saved snapshot. Current full-uACPI work and CXX are explicitly excluded.

Only this audit was written. No builds, tests, VMs, agents, or commits were run. Saved logs and linked objects were read on Spark2; source counting used only `arch-check.py`'s comment/literal masker, not its checker.

## Focused findings

- **Discovery and complete exclusions:** controller addresses come from parsed MADT resources, with bootstrap-CPU matching, duplicate/unsupported-topology rejection, x86 local-address override and GSI-base handling, and ARM GTDT timer selection. Every complete Limine-map entry is classified and checked for nonempty/nonwrapping extent and pairwise overlap, even far from a controller. Every classification except exactly RESERVED excludes device overlap, including usable RAM, bootloader/firmware storage, modules, bad RAM, mapped-reserved and framebuffer memory. Additional exclusions cover the entire image, every retained ACPI interval and the serial MMIO page. Device extents must be nonzero, page-aligned and mutually disjoint. A hole or RESERVED classification is not itself treated as device discovery.
- **Mapping authority and lifetime:** the one-shot claim follows complete validation and precedes publication. The private `Claim` cannot be minted through the public numeric helpers. Actual Device RW/NX mappings are installed through `Active::extend_mapping`, with at most 32 leaf pages per chunk, before changing VBAR/IDT. Existing extension admission, actual-table inspection and cache checks remain in force. ARM validates the whole selected redistributor extent before scanning; its 16 MiB limit and minimum 128 KiB stride fit the 128-iteration bound. The selected frame token retains the whole mapped region. Controllers retain their MMIO tokens in `ManuallyDrop`, including initialization failures. Authentic firmware relinquishment, sole-CPU ownership and absence of external DMA/alias owners remain explicit boot contracts, not conclusions derived from numeric addresses.
- **Boot wiring and retained backing:** the call follows frame/mapping smoke and precedes display borrowing. There is no subsequent additive mapping on this path. Failure prints outside the TIMER namespace, reports TEST FAIL and exits; it cannot fall through to a success marker. The display borrow remains permitted without revalidating the old IRQ descriptors. The ordinary end of the non-display block drops the `FrameOwner` wrapper, but the actual page-table arena and fault/image storage are permanent and non-reclaiming; dropping `Store` does not release or reset its one-shot backing. Thus this is not a dangling-table path. The contracts correctly prohibit later extension, reclamation or retry after the IRQ handoff.
- **EL1t and masking:** ARM admission checks EL1, SPSel=0 and DAIF=1111, and checks the entire dedicated IRQ-stack extent against the retained image. The existing image section mappings retain that static stack RW/NX. Previously approved assembly installs SP_EL1 without using the temporarily selected stack and handles the current-EL IRQ slots with a 48-byte frame. x86 requires IF=0 and retains the existing fatal exception resources while replacing IRQ gates. Local interrupts are enabled only after controller/binding/timer setup. Exercise errors return through disable-local, cancel and binding-mask cleanup; a guard also restores local masking on scope exit. Earlier initialization errors never enable local delivery. An unwind is not promised to finish device cleanup, but local delivery is masked and backing remains retained; the boot caller has no enclosing recovery/retry path here.
- **Actual arm/cancel/rearm:** both implementations start from count zero, arm a fresh 10 ms deadline, require count one, and observe a 20 ms quiet interval. They then arm another future compare, cancel it, reject cancellation completed at/after its deadline, and require count one throughout another 20 ms counter interval. Rearming must produce count two, followed by cancellation and another quiet interval. Unexpected counts, arithmetic failures and iteration exhaustion fail. No HLT/WFI wait can conceal missing delivery. The fixed counts placed in `Evidence` are downstream of these observations, not unconditional success stubs. The low-level timers perform real compare/MSR writes; no frequency or timer result is inferred from the machine name.
- **Evidence gate:** `test-timer.py` requires exactly one complete TIMER line, positive frequency, the expected counts, cancellation observation at least 10 ms, and ordering after MAPPINGS and before TEST. Its 10 ms threshold is weaker than the source's 20 ms quiet interval but still exceeds the cancelled deadline interval; it does not independently certify the documented 20 ms duration. The xtask call supplies a real log and propagates script failure, after checking the expected guest verdict, exit/lifecycle and timeout. Pass, deliberate-fail and display cases require timer evidence. In particular, an early IRQ failure cannot masquerade as the intended deliberate failure because it lacks TIMER evidence. Earlier-exiting component-fatal and memory-probe cases do not claim timer acceptance. The script alone is not a guest-completion oracle; that check belongs to xtask.
- **Integration and tests:** both architecture modules expose the facade; kernel and architecture-test crates depend on the dependency-free shared platform crate; workspace and layer declarations admit that dependency without a new policy exemption. The five host tests cover numeric classification, overlap/overflow/capacity failures, topology selection and redistributor stride/affinity. Their `cfg(test)` imports exclude privileged hardware code, so these tests are not represented as timer execution evidence.

## Stack budget and saved evidence

Read `spark-2:/tmp/irq-boot-parent-{host,arm,x86}.log`: five focused tests passed (66 filtered out), and both release links completed. Both linked kernels exist under `spark-2:/tmp/aluminos-irq-boot-parent-20261026/target/`. The saved firmware subtree has no diff from `fc2dc8e`.

The 512 KiB Limine stack request remains unchanged. Reading the saved linked prologues gives these frame reservations, including saved registers but excluding x86 return addresses:

| Function | ARM | x86 |
| --- | ---: | ---: |
| `kernel_main` (smoke inlined) | `0x209c0` | `0x34888` |
| IRQ mapping helper | `0xb0` | `0x68` |
| `Active::extend_mapping` | `0x11bb0` | `0x12188` |
| `preflight_extension` | `0x12b30` | `0x11548` |
| `publish_extension` | `0x17650` | `0x17bf8` |
| actual-store table inspector | `0x42a0` | `0x4278` |

Preflight and publication execute sequentially, so their frames must not be added together. The listed publication-chain frames total about 312 KiB on ARM and 394 KiB on x86, leaving headroom within 512 KiB for the remaining small call frames. Mapping executes while local interrupts are masked; ARM timer IRQs later use the separate 16 KiB stack. This inspection finds no introduced frame-budget blocker, but is not a whole-program maximum-stack proof.

The saved timer modules, tests and verifier match the reviewed bytes. **The saved `main.rs` differs:** it uses `.expect("timer interrupt acceptance")` instead of the current explicit diagnostic/TEST FAIL/exit branch. Therefore the saved links and frame measurements are evidence for that snapshot, not a claim that the exact current main has been linked. This source approval includes inspection of the current error branch. Parent owns the actual guest experiment and its resulting acceptance.

## Exact unsafe approval and identities

Approve these exact ceilings for this reviewed integration, with no spare capacity:

| File | Observed | Approved ceiling |
| --- | ---: | ---: |
| `arch/aarch64/irq_boot.rs` | 7 | 7 |
| `arch/x86_64/irq_boot.rs` | 7 | 7 |
| `tests/architecture/src/irq_boot_tests.rs` | 0 | 0 |
| `kernel/src/main.rs` | 25 | 25 |

Each facade's sites cover the mapping contract/two mapping-token blocks, mask guard, smoke contract and two hardware blocks. Main adds the single documented smoke call to its previous ceiling of 24. Other ceilings retain the prior approvals; this does not approve excluded work.

Reviewed SHA-256 identities:

```text
arch/aarch64/irq_boot.rs a6398d8d3e9188f9988bad6c8d48a79c7a0117476fb607c134e2996df3268491
arch/x86_64/irq_boot.rs 9fd128137d0dc11c638e904a18376f6298aa4965d31fdf6538bf43cf6fa4d7a4
tests/architecture/src/irq_boot_tests.rs ee2efa82d0e80be2ebff43107a2af667553e8255367cb419385475ad8b10218b
kernel/src/main.rs 9d684fee32f1de9bc525e54dacc7a303eb6902a19dc3096ae5bb8ddd6d5e7a14
scripts/test-timer.py 7f2c1f7dae4240cfbee552ac097979b723bfc51226be3994302cb1e51e65686d
xtask/src/main.rs 42e6923582a02cc5a6357fedbfb51cf18fffdf4e8805bacb8cbdabf3833ac5ce
arch/aarch64/INTERRUPTS.md 2f29e3fca88be4b4dfc76e5b9492e201c8528ef3a07ba53e126f75caf956225f
arch/x86_64/INTERRUPTS.md ce1443fbaa31a2726bed1c723972aaa90e28ed3b56fb7299c7c4298bd6e99389
```

Approval is conditional on the stated permanent-backing, authentic-discovery, sole-CPU and stable-counter contracts. It covers the first timer experiment only. Real delivery/cancellation/rearm and post-handoff display remain parent-owned guest evidence; SCI, ITS/MSI-X/LPI, general callbacks and full uACPI runtime remain outside this approval.
