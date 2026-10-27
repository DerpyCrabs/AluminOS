# System pinyin test engine — ADR0088

Scope: system-owned composition and real native-editor application of its owned
UTF-8 actions. This is not a guest, terminal or CJK rendering acceptance record.

Isolated checkout: `spark-3:/home/crab/Projects/AluminOS-runs/pinyin.U1gP1HSc`.
Pinned nightly: `nightly-2026-10-26`, `CARGO_BUILD_JOBS=8`.

Commands (all executed on Spark3):

```sh
cargo +nightly-2026-10-26 test --locked -p aluminos-interaction -p aluminos-text
cargo +nightly-2026-10-26 build --locked --release --target x86_64-unknown-none -p aluminos-interaction -p aluminos-text
cargo +nightly-2026-10-26 test --manifest-path tests/browser-interaction/Cargo.toml --target-dir target/pinyin-browser-interaction
python3 scripts/arch-check.py
fc-query --format='%{charset}\n' resources/fonts/DejaVuSans.ttf
```

The tests were copied before implementation. `evidence/pinyin-red.log` records
missing engine and editor APIs. `pinyin-green.log` records 12 service tests and
6 native-editor tests passing (five new tests, all 13 existing tests retained).
The editor test types nihao into a captured selection, verifies preedit does not
mutate the document, commits 你好 and transfers it through the real system
clipboard to a second editor. It also proves switching back to Latin cancels
preedit without modifying committed text.

`pinyin-x86.log` records the freestanding x86 library build. `pinyin-bridge.log`
records the existing three C-ABI/ownership tests, including terminal subprocess
cases; these exercise unchanged default Latin behavior, not Chinese rendering.
`pinyin-policy.log` is the passing lexical policy check, not an independent audit.
`pinyin-sources.sha256` records exact final remote production/test sources; local
source hashes match. Both production crates still forbid unsafe code and their
zero unsafe ceilings are unchanged. No new dependency or C ABI layout is added.

The retained actual DejaVu font charset lacks U+4F60 (你), U+597D (好), U+4E2D
(中), U+56FD (国). Its charset output is saved as `pinyin-font-charset.txt`.
The system rasterizer rejects missing glyphs rather than fabricating them, so
CJK fallback is a concrete prerequisite for native visible pinyin. A shell
engine selector, actual physical input/guest rendering and terminal↔Ladybird
clipboard acceptance remain open. No local builds/tests, ARM builds or VM runs
were performed for this change.
