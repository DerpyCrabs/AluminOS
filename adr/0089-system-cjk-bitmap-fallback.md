# ADR0089 — Bounded system CJK font fallback

Status: implemented; focused host raster/allocation and x86 build verified.
Independent review and actual pinyin guest integration remain open.

ADR0088's pinyin engine emits real Chinese text, but the embedded DejaVu font
lacks its glyphs. Loading another full outline font through fontdue eagerly
allocates parsed glyph storage; the existing Latin font already retains ~19 MB.
Use genuine bitmap fallback for system text instead of increasing the heap,
fabricating glyphs or including only the nine test dictionary outputs.

Pin GNU Unifont 18.0.01 source glyphs and its upstream unassigned list, license
and attribution. The derivative is named AluminOS CJK Bitmap and remains
OFL-1.1. The source and deterministic offline converter remain in the repository;
no network/font generation runs during the guest build. HTTPS-obtained hashes
are content pins, not a signature-validation claim. Provenance and primary
upstream references are in `resources/fonts/cjk/NOTICE.md`.

Pack CJK ranges U+3000–U+9FFF, U+F900–U+FAFF and U+FF00–U+FFEF into 33-byte
records (width plus 16 bitmap rows). Exclude unassigned placeholder glyphs.
The result is 29,349 assigned glyphs in 970,992 read-only bytes. Runtime lookup
is bounded, safe and allocation-free; the original artwork is unchanged.

`Font::embedded` first uses DejaVu; only missing primary glyphs select fallback.
`Font::parse` remains single-font, preserving its explicit trusted-input behavior.
Bitmap scaling is nearest-neighbor, bit-exact at 16 px, within the existing
8..48 size bound. Metrics account for bitmap ascent/advance; color, clipping,
UTF-8 caret geometry and source-over use the retained Frame contract. Missing
planes still fail with MissingGlyph. No shaping or smooth-outline CJK claim.

No new dependency, unsafe site, architecture-specific code or native protocol is
introduced. Font data has its own license; Rust code remains MIT. Caller IRQ
allocation contracts and UI/editor ownership are unchanged. Browser Skia resources
are independent and not silently replaced by this system font.

## Evidence

`tests/cjk-font/README.md` records Spark3-only red/green, deterministic conversion,
real bit fixtures, scaled clipping, unchanged Latin raster, allocation accounting,
x86 freestanding compile and source-policy result. Parent inspected the actual
production preview `你好，中国！ café 我是中国人 谢谢`.
Measured font resident heap remains 19,011,464 bytes; fallback adds only immutable
image data. CJK frame storage is 81,920 bytes in the measured 640-pixel line,
released after drawing; font drop returns to baseline. These are host allocation
measurements, not guest timing or Linux-relative performance.

Remaining work: shell/native terminal input-method selection, actual x86 pinyin
physical input and screenshot acceptance, then cross-application clipboard.
This change alone does not establish a running CJK desktop or whole M4.
