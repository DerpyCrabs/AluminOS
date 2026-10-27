# CJK system font verification — ADR0089

Isolated Spark3 checkout:
`/home/crab/Projects/AluminOS-runs/cjk-font.u6LfQUTN`.
All builds/tests/rendering ran there, with nightly-2026-10-26 and max eight jobs.
No local builds/tests, ARM targets, guest runs or agents.

- `cjk-red.log`: two new raster tests fail on actual `MissingGlyph` before the fix.
- `cjk-final-green.log`: all five raster tests pass. Exact original `你`/`好`
  source-row fixtures independently check the packed lookup, bit order, alpha and
  pixels at 16 px; clipping/geometry at 8/16/24/32/48 px and unchanged Latin output
  pass. Unsupported U+20000 still fails; trusted `Font::parse` remains single-font.
- `cjk-asset-final.json` and `cjk-reproduce.log`: output matches deterministic
  conversion from pinned source hashes, 29,349 glyphs / 970,992 bytes. Earlier
  `cjk-asset.json` records the initial table before fullwidth punctuation inclusion;
  the final table includes the documented third range.
- `cjk-x86.log`: actual no_std x86 library release build passes.
- `cjk-allocation.log`: resident parsed font remains 19,011,464 bytes, same as the
  previous full DejaVu measurement. The measured CJK line uses 81,920 frame bytes;
  after line/font drops, counts return to their respective baselines. Static font
  bytes are excluded from heap counts and explicitly recorded separately.
- `cjk-preview.log`: production `ui/font/examples/preview.rs` generated the actual
  `system-cjk.ppm`. Parent inspected `system-cjk.png`, a format-only conversion;
  real Chinese glyphs and mixed Latin text are visible.
- `cjk-policy.log`: lexical source policy passes; this is not an independent audit.
- `cjk-sources.sha256`: exact final executed sources and embedded data. Local
  hashes match the retained remote records.

Commands:

```sh
python3 toolchains/fonts/cjk-bitmap.py resources/fonts/cjk --check
cargo +nightly-2026-10-26 test --locked -p aluminos-font
cargo +nightly-2026-10-26 build --locked --release --target x86_64-unknown-none -p aluminos-font
cargo +nightly-2026-10-26 run --locked --release -p aluminos-font --example allocation
(cd ui/font && cargo +nightly-2026-10-26 run --locked --release --example preview)
python3 scripts/arch-check.py
```

The upstream 41 MB source tar and exact extracted licensing/copyright inputs are
retained remotely under `upstream/` and `unifont-18.0.01/`. The repository contains
all font glyph sources needed for reproduction, licenses, attribution and source
pins; see `resources/fonts/cjk/NOTICE.md`. Guest/terminal pinyin, shell selection,
CJK shaping and browser-font fallback are not established by these host results.
