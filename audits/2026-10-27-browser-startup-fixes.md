# Browser startup fixes — independent narrow source review

2026-10-27. **Source-only approval for the five scoped x86 deltas: no consequential semantic, ownership or validation defect found. This is not browser acceptance.** Prior activation, lifecycle, owned-VM and thread reviews remain dependencies; this review does not reopen or approve unrelated changes in the broad working tree.

Only this audit was written. No source edits, tests, builds, guest execution, agents or commits were performed. Inspection used local sources and saved evidence, plus read-only Spark2 hashes and ELF disassembly. The parent owns the separately running current guest, roadmap and policy decisions; no result from that guest is claimed here.

## Findings

1. **Real libc++ override bounds and retention.** `arch/x86_64/linker.ld` brackets `KEEP(*(__lcxx_override))` inside the existing RX `.text` output. It preserves actual executable allocation functions, not empty placeholder symbols. The closest upstream object evidence records the genuine AX section and four allocation functions. Saved original/no-KEEP failures and both successful linker fixtures establish the relevant GC regression. The actual 76-archive link evidence places all four complete functions within `[0xffffffff82f7ccf4, 0xffffffff82f7cdea)`, with ordinary alignment padding permissible inside the range, no strong undefined symbols, and the unchanged production layout check passing. The historical linked ELF is `ffe1c2832f608dc41124deb8bb7749e774406eb3b3b845d521b5b5db563b6db6`; it is distinct from the final image below. Sources: `tests/browser-link-layout/{README.md,evidence/actual-range.log,evidence/actual-layout.log,evidence/provenance.txt}` and retained red/green logs.

2. **RSP observation stays architectural.** `arch/x86_64/context.rs::stack_pointer` contains the read-only `mov` with `nomem`, `nostack`, `preserves_flags` and `inline(always)`. The safe return is a numeric observation, with no dereference, ownership or extent guarantee. Browser and thread callsites retain their separate authenticated stack lookup, containment and remaining-capacity checks. The browser still excludes the dispatcher and checks identity plus hardware TLS; the thread adapter still calls `admits_stack`. Moving these two identical reads to the existing architecture context API does not relax admission or add a foreign-code boundary. This approval is x86-only.

3. **Finite callback capacity matches the real image.** `MAX_CALLBACKS` rises from 256 to 2048 for the actual 2024-entry init array. Preparation still checks arithmetic, alignment, RO file extent, capacity and every entry's RX membership. Exposure still compares every loaded pointer with the authenticated original before producing callback slices; caller ABI/retained-image obligations remain unchanged. Three inline arrays grow by `(2048 - 256) * 8 * 3 = 43008` bytes per `Prepared`, not a heap allocation. Saved real-file parser red/green evidence retains oversized rejection and executes no constructors. Read-only disassembly of the final ELF confirms `kernel_main` reserves `0x630d8` bytes plus six saved registers, below the actual 1 MiB boot-stack request. This frame observation is not a whole-call-chain high-water proof. The browser initial owned stack remains 1024 pages (4 MiB), and prior mapping-stack admission remains intact. No consequential stack regression was identified in this scoped increase.

4. **Pinned x86 O_LARGEFILE admission.** `personality/libc/runtime/src/abi.rs` admits `0o100000` in the existing allowed mask. It changes neither access/create/truncate semantics nor other unsupported-bit rejection. The private ABI is explicitly pinned x86 mlibc; native offsets/read-at already use 64-bit values and stat size is 64-bit. Saved target-sysroot ABI compilation and focused Fontconfig regression support the value and no-op large-file semantics, including continued O_DIRECT rejection. This does not claim another architecture's flag ABI or a successful browser font load.

5. **Inspection optimizations retain validation.** `ManifestLookup` holds an immutable manifest borrow and one previous mapping reference for a single inspection. All insertion paths reject virtual overlap, so a containing cached range is the unique original lookup result. Misses perform the same search and replace the cached value, including clearing it for holes. A fresh inspection creates a fresh cache; it cannot survive publication or manifest replacement.

   `ExtensionOverlay::touched[P]` is exact membership of tables with staged writes, not cached validity. Both plan constructors initialize it false; successful `write` sets membership before incrementing count. Commit reconstructs membership from every retained write using checked indexing, so sorting/transfer cannot lose it. `read` validates table identity and slot before indexing, searches the original write list for touched tables, and otherwise reads the actual old store or the existing invalid value for new pages. Duplicate-write, expected-value and capacity checks remain present. An untouched table skips only an impossible write-list match, never its actual slot read/decode.

   The original inspected APIs still traverse every reachable slot, resolve physical table identities, reject cycles/shared children and unreachable allocations, reconstruct root/VA geometry, validate actual leaf PA/kind/effective permissions, reject extra/missing leaves, and preserve manifest alias policy. Existing retained-empty-ancestor semantics are from the prior owned-VM change, not introduced by these optimizations. Old-tree, prospective-tree and post-publication inspection remain; neither optimization transfers ownership or publishes memory itself.

## Evidence and limits

Read saved evidence under `tests/browser-build/evidence/{first-guest,second-guest,third-guest,profile,cached-guest}`. The first guest fails callback admission with exit 35. The second gets past that gate and reports the Fontconfig open failure; later saved runs time out. Their result records explicitly reject browser acceptance even when bootstrap screenshot checks pass. Original failed runs are preserved.

The eight original QMP samples locate seven observations in Walker and one in intentions; five are attributed to manifest search in the saved profile analysis. This is bounded sampling, not a statistical benchmark or deadlock proof. Cache-only raw samples include `0xffffffff800181ba` and `0xffffffff800181b0`; read-only disassembly of `lookup-proof/kernel.elf` confirms these are the overlay write-list comparison/40-byte stride loop. This supports the targeted membership optimization, not a measured final speedup.

`profile/overlay-tests.log` records 18 passing checks: one cache test, 15 table checks and two production x86-store checks. `profile/overlay-mutation-red.log` records the real-store removal/protection/reuse test failing under the reported missing-membership-update mutation. These are inspected saved results, not reruns or universal proof. The current guest's completion, genuine browser HTTPS response, rendered browser and input behavior remain unestablished by this review.

## Exact unsafe changes and artifact identity

Counts independently used only the repository scanner's comment/literal masking function, not its policy/test runner. The two callsite unsafe blocks become safe calls, consolidated into one architecture unsafe block: net minus one keyword across these three files. No other scoped unsafe addition occurs.

| File | Previous → current exact ceiling |
| --- | ---: |
| `arch/x86_64/context.rs` | 14 → 15 |
| `kernel/src/browser_guest.rs` | 40 → 39 |
| `kernel/src/personality_threads.rs` | 22 → 21 |
| `kernel/src/main.rs` | 33 → 33 |
| `arch/x86_64/cxx_image.rs` | 15 → 15 |
| `personality/libc/runtime/src/abi.rs` | 0 → 0 |
| `kernel/memory/src/tables.rs` | 0 → 0 |

The registered context/browser/thread/main ceilings match. No reserve or new generic-memory unsafe allowance is approved.

Independently hashed final `spark-2:/tmp/aluminos-browser-callbacks.pJkFOnEr/overlay-proof/kernel.elf`:
`06c561ee9b972a87c58d31a85ee30519ec4c432b1a58e24329512cdf463ff696`.
That directory retains source, manifest, actual link and passing layout evidence. All eight inspected local files match its frozen source copies byte-for-byte by SHA-256:

```text
44c748f78ee678415cc430b88ee513b4014c78c49aa21ae0f18d5394eda9f93d  arch/x86_64/linker.ld
11797a90d73b4ae49fc96769e75d7d7987837555352ef5af8f948b5188f35c66  arch/x86_64/context.rs
3310029cb627cec8a785f9fd4d33dc58248e21a68b74131897b4f44b93d1f2ca  arch/x86_64/cxx_image.rs
945d2fe9d696dbeca72ac39c66ecd836412750b813a4e5c5d179561594ae9994  kernel/src/browser_guest.rs
0215024330edf9928980efa10e987bdd8f72acc38147bd185907da6716084a01  kernel/src/personality_threads.rs
b93a85541743e4b30cbaa83f36361d45477b9c069de8da7dfab973c16d97d59e  kernel/src/main.rs
38ee4859b558914c884ce7396946f0f52f8d097c00f0eee09803c7a1df9cc9b7  personality/libc/runtime/src/abi.rs
570c1318222557da1ff506459fab050727cea6664d56732b92fc3b09a5d866b4  kernel/memory/src/tables.rs
```
