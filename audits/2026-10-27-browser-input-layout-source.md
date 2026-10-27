# NativeView input queue layout source review — 2026-10-27

**Disposition: approved for the narrow C++ layout correction. No consequential blocker found in the inspected recipe, known header consumers or selected derivative artifacts. The old linked image demonstrably mixes NativeView layouts; the new linked image corrects the queue offset. This is not guest or whole-goal acceptance.**

Read-only local and Spark2 source, archive, hash and disassembly inspection. No builds, tests, VM runs, ARM work, agents or commits were performed. Only this audit was written. Saved test/link/layout logs were read, not rerun. The parent owns focused guest verification.

## Confirmed failure mechanism

Read `tests/browser-input/evidence/fault-guest-01/qmp.jsonl` and its failed result. The register sample records halted CPU RIP `ffffffff80001861`, RSI zero and CR2 `fffffffffffea828`. The stack at RSP `00000400003fe200` begins with error code zero, saved RIP `ffffffff80155606`, CS `0x28`, RFLAGS `0x206`, saved RSP and SS. The CPU's current RIP is the fatal halt location, not the original faulting instruction.

Independently hashed Spark2 `/tmp/aluminos-browser-input-queued-01/queued-kernel.elf`:

`c644eab32248a63a74af6cc030e1041c08843eb229130216df48be8b1996bad9`.

Disassembly of that exact ELF places saved RIP at `AK::Queue<Web::QueuedInputEvent, 1000>::enqueue`, instruction `cmpq $0x3e8, -0x157d8(%rsi)`. With RSI zero this accesses exactly the recorded CR2. The preceding instructions inspect the queue's first word, then load its next word into RSI. Retained stack return address `ffffffff80154e5b` follows the entry helper's call to this queue function; `ffffffff80154ff8` follows the pointer export's call to the entry helper.

At `ffffffff80154da5`, the old entry helper adds `0xf8` to the actual NativeView pointer. In the same ELF, `NativeView::input_event_queue()` at `ffffffff81d13ca0` returns `this + 0x100`. The current header puts `m_paint_refresh_timer` immediately before `m_inputs`. Thus stale entry code treats the timer field as the beginning of the queue; the next word is the actual queue's first word. The observed nonzero first word and zero next word are consistent with the timer plus an empty real queue. This is a concrete layout mismatch with a matching fault mechanism, not merely a hypothesis based on a timeout. QMP input acknowledgements do not establish successful frontend handling.

## Recipe and complete known consumer set

Inspected `toolchains/cxx/browser-interaction/combine-render.py`, current NativeView/Engine/entry sources and the saved compile commands in `tests/browser-input/evidence/layout-01`.

- `NativeView.cpp` defines the object, constructor, allocator and its inline/virtual implementations.
- `Engine.cpp` includes `Engine.h`, which includes `NativeView.h`, and instantiates `vm.heap().allocate<NativeView>`. It must agree on object size and layout, even when its API signature is unchanged.
- `browser-entry/entry.cpp` includes `Engine.h`, holds the rooted concrete final type, accesses callbacks and inlines the queue accessor and queue size check. Rebuilding only the implementation and allocator leaves this consumer stale.

Local source include search and a read-only search of Spark2's native Ladybird `.cpp`/`.h` sources found no additional direct NativeView/Engine header consumers beyond this chain. The entry translation unit lives outside that upstream tree and was inspected separately. All three layout-dependent translation units are now rebuilt. The new overlay include directory precedes both the old Interaction overlay and original source includes; all commands target `x86_64-unknown-aluminos` with the retained LLVM19/sysroot flags. Engine is copied from the recorded compile-command source into the overlay; its frozen SHA matches local Engine.cpp (`2e38325f415fb7c0a6e9c7ab572b2f09e8ef663525547867363a7f631bd6ea5c`).

The LibWeb Document/FormAssociatedElement patch forward-declares free notification functions taking LibWeb references. It does not include NativeView or instantiate/access its layout. Retaining the already patched LibWeb archive is appropriate for this correction. No C++ semantic change, C ABI change, queue-limit change or Rust unsafe-budget increase is needed or introduced by this recipe correction. Earlier unsafe-policy obligations are outside this delta and are not recertified here.

The recipe creates a fresh output directory, copies preserved archives and replaces members there. It rebuilds entry.o instead of carrying forward the old entry archive unchanged. Independently compared archive member names/order and member hashes against the preserved Interaction archives: only `Engine.cpp.o` and `NativeView.cpp.o` change in webview, and only `entry.o` changes in entry. The member lists/order remain identical. Both `x86_64-browser-system-input-01` and `-02` remain present; the new published archives have read-only permissions. This review did not mutate either generation.

## Pins and retained evidence

All six source hashes in `render.lock.json` match current local files, including the corrected combine recipe. Frozen source hashes in Spark2 `build/x86_64-browser-system-input-02/source` match the local layout-01 provenance and current corresponding sources. Independently hashed the selected remote archives; they agree with render.lock, provenance and the retained layout input manifest:

| Selected archive | SHA-256 |
| --- | --- |
| `system-input-02/libaluminos-browser-interaction-entry.a` | `ba82485e8bdf5350cf54a69ba7c2192e91becd19f331744bdf6845d9e159b136` |
| `system-input-02/liblagom-webview.a` | `59fab8358146d18a2422eea34baf8e8ced1e212b74f59d5252a81395aa381546` |
| `browser-interaction/liblagom-web.a` | `35293f5fc4242ed2e38b81c0a08eb06253fa42ca05901c86f7bd41b9d81c6dcb` |

Paths in the table are under Spark2 `/home/crab/Projects/AluminOS-cxx-entry/build/x86_64-browser-` for the two `system-input-02` entries; the LibWeb entry is under `build/x86_64-browser-interaction`. The manifest's temporary archive paths and render.lock's published paths identify the same hashes. `browser-inputs.py` reads this derivative lock and authenticates source pins before applying the replacements; the updated lock is consumed by the actual input-freezing path.

`check-queue-layout.py` disassembles the real entry and NativeView objects with the specified objdump and compares the inlined queue adjustment with the actual accessor offset. Saved `layout-red.log` records `0xf8` versus `0x100` and the intended assertion failure; `layout-green.log` records `0x100` versus `0x100`. This is a useful focused compiled regression for the pinned compiler's instruction form. It is not a general ABI verifier, a proof of allocator sizing by itself, or a runtime input test. Allocator consistency here rests on rebuilding Engine against the same header.

Independently hashed `/tmp/aluminos-browser-input-queued-01/input-layout-kernel.elf`:

`23a1cf08bb44d3296ecb00ca2a5bc1da3eb34585aee584cf7a9d798674ca6eb8`.

Its linked entry helper now adds `0x100`, matching the linked NativeView accessor. Its queue size field load also moves from `0x110` to `0x118`; the size limit remains 256. This independently checks the final linked artifact, beyond the object-level saved result. `input-layout-link.log` records successful release linking and `input-layout-check.log` records page-aligned image sections/full LOAD coverage. These retained results do not establish actual event delivery or rendering.

## Acceptance boundary

The earlier rejection and polling source approvals remain bounded source reviews. This finding explains how those Rust paths could reach a genuine C++ pointer entry and still fault because a stale separately compiled consumer survived. Their failed guests are not upgraded.

The focused new x86 guest must still demonstrate genuine native Ladybird HTTPS input delivery, continued editing after ordinary rejection, system IME/preedit, clipboard behavior and the resulting rendered state. No stub success, completed end-to-end acceptance or absence of further runtime faults is claimed by this audit.
