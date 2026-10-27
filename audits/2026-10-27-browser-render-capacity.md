# Browser rendering and owned-map capacity — narrow source/stack review

2026-10-27. **No consequential implementation or stack blocker found in the scoped x86 changes. Source/stack approval only; browser rendering acceptance remains parent-owned and unestablished by this review.** Before closing source-policy integration, register exactly `boot_store.rs = 16` and `owned_burst.rs = 6`; the inspected policy still has 12 and no entry, respectively. No spare unsafe allowance is approved.

Only this audit was written. No implementation edits, tests, builds, VMs, agents or commits were performed. Inspection used local source and read-only Spark2 source, saved logs, hashes and existing linked disassembly. Dependencies are `2026-10-27-browser-startup-fixes.md` and `2026-10-27-owned-vm-integration-source.md`. This does not approve unrelated working-tree changes, Interaction integration, ARM, or a future guest result.

## Reviewed outcome and ownership

`personality/libc/browser/NativeView.cpp/.h` marks the successfully created fresh top-level traversable Visible before resize. It owns a `RefPtr<Core::Timer>`, starts a repeating 16 ms rendering-opportunity callback, and stops/releases it before destroying the traversable during close. The callback captures no view or page pointer. The closest working upstream example, Spark2's pinned `Services/WebContent/PageClient.cpp:72–81`, uses the same repeating timer and `queue_task_to_update_the_rendering()` callback. The change addresses two separate prerequisites: visibility admission and refresh opportunities. It does not establish that a painted frame reached the display.

The actual isolated C++ artifact uses the pre-Interaction source recipe in `toolchains/cxx/browser-visibility/{build.py,refresh.py}`, not the entire current shared NativeView source. `refresh.py` adds the field to an overlay header and recompiles both NativeView and Engine against it, covering Engine's allocation/layout dependency. Saved compile statuses are both zero; provenance records only `Engine.cpp.o` and `NativeView.cpp.o` changed in the archive. This review approves the scoped visibility/timer delta in shared source and that isolated recipe, not binary equivalence of the shared Interaction derivative.

The x86 owned path now instantiates a 256-write plan and uses 248-page chunks, leaving eight entries for ancestors. A contiguous chunk shorter than a PT's 512 leaves can cross at most one boundary at each ancestor level; the reserve is sufficient for this four-level geometry. The ordinary public extension and legacy storage methods remain bounded at 64. Bounded admission, publish and replace reject zero or bounds above 256. The whole-allocation maximum stays 7168 pages (28 MiB); the manifest stays 512 entries. Neither limit becomes an allocation guarantee, and batching does not eliminate finite manifest/table exhaustion.

The larger plan changes capacity, not authority. Normal backing still needs retained RW/NX physical coverage; device checks remain. Owned reservation still verifies vacancy including guards, advances monotonically, and cannot be reused after failure. Authentic Pages move into `ManuallyDrop` before publication; partial map/change failure cannot return backing. Protection invalidates the owner before changes; unmap extracts Pages only after every chunk succeeds. Preflight can restore the unchanged verified wrapper, but Runtime and Host still poison on the operation error. Post-staging failures do not restore the wrapper or free backing.

Storage checks the entire list before its first write: same arena/table identity, bounds, duplicate destinations and expected descriptors remain checked. Replacement preserves only the caller-specified hardware bits, with x86 still supplying 0x60. Old-tree and prospective-tree inspection, actual readback, cache/control/fault checks, real CR3 reload even on callback error, and actual-root inspection remain. The generic publisher still commits manifest/allocated metadata only after callback success and independent inspection. No missing validation or premature ownership release was found.

`Error::Tables(stage, cause)` and Runtime `OwnedMemory` retain the preflight cause; `irq_boot` handles the added variant. Host diagnostics set poison and write through the retained browser console. Backend fatal diagnostics and `boundary_fatal` do not query Host health, mask state or scheduler context after poison. The native-service error closures diverge through the fatal hook rather than returning through an IRQ-mask destructor. The diagnostic change does not introduce recovery or success after failure.

## Linked stack accounting

Read existing `spark-2:/tmp/aluminos-browser-refresh-01/owned-burst.disasm`, including calls and prologues, against the supplied link evidence. Reservations below exclude saved registers and return addresses:

| Linked function | Reservation | KiB |
| --- | ---: | ---: |
| `extend_mapping_inner::<256>` | `0x13f98` | 79.90 |
| `preflight_extension::<256>` | `0x15b78` | 86.87 |
| `publish_extension::<256>` | `0x1ba48` | 110.57 |
| `change_owned` | `0x35548` | 213.32 |
| change `PreparedExtension::publish` helper | `0x2c88` | 11.13 |
| Store/overlay `inspect_tree` | `0x4258` | 16.59 |
| `kernel_main` | `0x634a8` | 397.16 |
| `browser_guest::run` | `0x738` | 1.80 |
| Host map/protect/unmap | `0x128` / `0xe8` / `0x108` | below 0.30 each |

The supplied approximate “405 KiB” main-frame figure is superseded by the actual reservation above: 406696 bytes, or 397.16 KiB, plus six saved registers. `extend_mapping_inner` calls preflight and publication sequentially; their frames must not be summed as simultaneously live. Its larger publication-plus-inspection chain reserves 212024 bytes (207.05 KiB) across those three large frames. The change path includes the separate publication helper: 246824 bytes (241.04 KiB) before smaller frames. Store/overlay inspections are sequential, with bounded four-level walking beneath each.

The normal initial browser stack-map chain retains main, browser run and Host map: its listed reservations total 620864 bytes (606.31 KiB), leaving 427712 bytes inside the actual 1 MiB boot-stack request before saved registers, returns, walkers and small helpers. Those small additions do not threaten this margin. The browser initial task stack remains 4 MiB. Child stacks require at least 1 MiB, and browser VM admission independently requires at least 768 KiB remaining at the authenticated current RSP. The approximately 242 KiB change chain, including the publication helper and ordinary walk overhead, fits that remaining allowance with substantial room.

This is static accounting of the inspected normal paths, not a runtime high-water measurement or a universal bound on foreign callbacks, panic/fault paths, future links or unrelated bootstrap calls. No stack-size increase or reduction of admission checks is needed for the reviewed delta.

## Evidence and exact budgets

The saved latest pre-batching guest serial log is under `spark-2:/tmp/aluminos-browser-table-error-guest-01/target/xtask/logs/run-1793059975860327075-1328535/x86_64-browser-1793059978020659425-1328535/serial.log`. It records HTTP headers=200, bytes=2002, finish=0, then `OwnedMemory(x86 extension preflight: Manifest(Capacity))`, native-service fatal and TEST FAIL. Successful HTTP transfer is not browser render acceptance.

Saved `owned-burst-tests.log` retains the original failed assertion that publication writes exceeded 64. Newly initialized unreachable tables need initialization writes, so that fixture did not force the intended publication case. The corrected fixture prepopulates destination PTs on both sides of the boundary. `owned-burst-green.log` records the owned-burst test and both removal tests passing; `owned-burst-link.log` records the actual optimized x86 link succeeding. These are inspected existing results, not reruns.

The corrected test uses the real x86 encoder/store, rejects legacy publication/replacement limits, exercises larger publish/protect/unmap across a PT boundary, and verifies retained HHDM coverage and actual-root inspection. Its separate synthetic 128 MiB manifest experiment fails with 56-page chunks and uses 133 entries with 248-page chunks. That is metadata-pressure evidence, not one admitted 128 MiB owned allocation or a prediction of the browser's exact manifest usage. It does not prove final browser capacity sufficiency.

Independent keyword counts use only `scripts/arch-check.py::code_only` and a word-boundary count, including declarations/tests, without running the policy scanner:

| File | Exact count / approved ceiling |
| --- | ---: |
| `kernel/src/boot_store.rs` | 16 (previous 12; two methods plus two forwarding blocks) |
| `kernel/memory/tests/owned_burst.rs` | 6 (new) |
| `arch/x86_64/memory.rs` | 16, unchanged |
| `arch/x86_64/runtime.rs` | 19, unchanged |
| `arch/x86_64/mapping_owner.rs` | 8, unchanged |
| `arch/x86_64/irq_boot.rs` | 9 |
| `kernel/src/acpi_host.rs` | 37 |
| `kernel/src/personality_backend.rs` | 14 |
| `kernel/src/browser_guest.rs` | 39 |

The eight reviewed Rust integration files (all rows except the new test) match the corresponding Spark2 `.../aluminos-browser-callbacks.pJkFOnEr/source/` copies by independently compared SHA-256. The current local new test hashes to `8b02a01010657eda8ff497acfbbc677a4518041c0422baa8d3c995c80f0c1058`.

Independently hashed supplied ELF `spark-2:/tmp/aluminos-browser-callbacks.pJkFOnEr/fresh-cargo/x86_64-unknown-none/release/aluminos-kernel`: `7a1ced85f54bdcdcaf2d87a36176fff5ae83a638ec929cd919fe9d9a2a07ba84`.

Independently hashed isolated refresh archive: `266b4e67f86b7678d73cf41fa2aad640affe9894c600e827fd5fa37cc3def535`; overlay NativeView.cpp: `26d33dda5eafcc555fb62fea8a4716615d5c87848dd0c7d515267d1e79837bd7`; overlay NativeView.h: `58b1cf8177cfd165ba1d3630fdb5e33784e9af8b6a15755c4bdfb5f2a8143a0f`. These match retained provenance. The parent owns final evidence/doc freeze, exact policy registration and new guest acceptance.
