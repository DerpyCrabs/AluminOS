# First display source review — 2026-10-26

Disposition: **source approved, conditional on runtime evidence on both architectures. No source blocker found in the reviewed diff against `16708a44dad79aff130fd1b28d8fa34910277f0e`. Exact unsafe ceilings below independently approved.** This is approval of the first retained-panel CPU-stage demonstration, not the whole desktop goal or guest-display acceptance.

Read ADR-0011 including its final pinned-loader/binding/cache addendum, the architecture contracts, actual display/boot/desktop implementations, owned-memory and paging changes, x86 cache/transition changes, and QMP/screenshot/provenance wiring. Component recovery is already accepted by the component-unwind acceptance audit at this base; its earlier source audit's runtime block does not apply.

## Findings

- `boot_display::discover` copies scalar fields only and selects supported 1024×768 geometry against actual `MEMMAP_FRAMEBUFFER` entries. Checked HHDM subtraction, both exclusive ends and the complete rounded page envelope precede construction. Generic reserved holes remain omitted. The retained boot-map builder rejects overlapping source regions; manifest insertion and architecture checks reject framebuffer aliases with retained RAM/image/firmware. ARM's subsequent UART insertion also rejects a differing-kind physical alias.
- `ValidatedBootDisplay` is deliberately copyable numeric evidence, not write authority. Its safe constructor cannot authenticate a reservation and documents that limitation. Authenticity/exclusivity is carried through the explicitly unsafe takeover contract. Both architecture owners require exactly one matching resource mapping and reject missing, duplicate or extra framebuffer mappings. Both finish actual-root whole-tree inspection before exposing a claim. ARM puts scanout only in the final high root. Encoders/decoders preserve distinct `BootFramebuffer` 4 KiB RW/NX coverage; normal memory checks and capacity limits remain intact.
- The retained `Active` issues a one-shot noncloneable `BootDisplay` borrowing it mutably. Private construction, no escaping framebuffer references/slices, and lifetime retention prevent safe callers from making another writer from copied metadata. Mapping/control stability and sole-CPU ownership remain explicit trusted-boundary obligations.
- `present_words` validates dimensions, stride, format and premultiplication before callbacks. Checked geometry bounds all aligned word writes to visible pixels using destination pitch and mask shifts. It neither reads scanout nor writes row padding. Premultiplied RGB over black is handled correctly without unpremultiplication. The ordinary display crate forbids unsafe code; new generic implementation files have zero unsafe sites. Architecture register access, volatile stores and barriers stay under `arch/`.
- ARM accepts MAIR1 only as `ff` WB or `44` NC, preserving slots and control state. WB uses `CTR_EL0.DminLine`, checks the rounded clean envelope against the retained pages, cleans every line with `DC CVAC`, and completes with `DSB SY`; NC still completes with `DSB SY`. x86 validates actual PAT5 WC and complete bounded MTRR coverage separately from unchanged strict Normal/arena WB checks. Undefined MTRR overlaps fail; activation rechecks borrowed coverage and control state before and after CR3 replacement. Presentation completes with `SFENCE`.
- Independently checked Intel's primary table: PAT WC combines with supported resolved UC/WC/WT/WB/WP as WC. UC dominance during MTRR overlap resolution is distinct from PAT combination. This agrees with ADR-0011 and `verify_framebuffer`; no Normal-WB weakening is needed. References: [SDM revision 089, volume 3A table 13-7](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf), including the [WP continuation in Intel volume 3A](https://cdrdv2-public.intel.com/835754/253668-sdm-vol-3a.pdf).
- After heap initialization and the same boot's accepted component smoke/recovery sequence, the demo retains one Scene and one Frame, moves the second panel using the same NodeId, and presents again. The ready marker and TEST PASS follow publication. This is final-state evidence, not evidence of an observed animation, input, window management or general recovery of display components.
- The default test list contains ten cases. Existing cases retain the original lifecycle classifier; display has its own strict classifier. Display requires unique ordered exact ready/PASS markers, no FAIL, an acknowledged screendump whose actual P6 dimensions and seven RGB samples pass, requested and acknowledged QMP quit, exactly `host-qmp-quit`, exit 0 and no timeout/rejected lifecycle. The pump rejects guest shutdown for display and deletes prior captures before retrying. Screenshot checking remains within the deadline. No guest-shutdown success is claimed for host cleanup.
- Builds use the immutable per-invocation source snapshot and verify its manifest after build. Per-case kernel/config/loader hashes, pinned firmware hashes, commands, QMP/serial logs and final screenshot hash remain recorded. Full runner success additionally requires boot-state, takeover, filesystem and component verifiers. As with existing cases, `result.txt` alone precedes those Python verifiers and is insufficient acceptance evidence.

## Exact unsafe approval

Source inventory used only the repository's comment/string masking function, not the policy/test suite. Counts include declarations, blocks and unsafe attributes.

| File | Observed / approved ceiling |
| --- | ---: |
| `kernel/src/main.rs` | 19 |
| `arch/aarch64/memory.rs` | 10 |
| `arch/aarch64/display.rs` | 5 |
| `arch/x86_64/memory.rs` | 10 |
| `arch/x86_64/display.rs` | 3 |
| `arch/aarch64/transition.rs` | 1 |
| `arch/x86_64/transition.rs` | 4 |

Main's increase is the framebuffer request section attribute. The memory totals include takeover wrapper declarations/forwarding blocks and exclusive display construction. ARM display's five sites are CTR read, private unsafe constructor, volatile write, cache clean and completion barrier; x86's three are constructor, volatile write and fence. Transition counts remain unchanged. New generic display, boot adapter, desktop and harness modules retain ceiling zero. This approves these exact sites/contracts, not spare capacity or unrelated future additions.

## Remaining evidence

The parent reports both display kernels compiled and 46 platform tests on Spark3 under `/tmp/aluminos-arch-display-build`, plus focused 20 Rust and Python harness checks on Spark2 under `/tmp/aluminos-display-harness-isolated`. These are supplied context, not rerun or independently retrieved results in this review.

Require both focused guests to establish the returned mode/cache state, actual owned-root inspection and post-switch ACPI/serial operation, same-boot component recovery, inspected final screenshots and successful complete harness/provenance records. The current samples establish final colors/overlap/changed region; the scene does not exercise a child extending beyond its clip, so do not claim a separate clipping stress test. No tests, builds, VMs, agents, implementation edits or commits were performed by this review. Only this audit was written.
