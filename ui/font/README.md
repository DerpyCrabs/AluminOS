# System single-line font raster

`aluminos-font` is a standalone `no_std` + `alloc` crate with unsafe code forbidden
in its production library. It uses real DejaVu Sans outlines via fontdue 0.9.5,
with `default-features = false` and only `hashbrown` enabled. Neither fontdue
`std`, `simd`, nor parallel parsing is enabled. It is a root workspace member.
`Font::embedded()` also uses a pinned read-only CJK bitmap fallback (ADR0089).

**Do not wire this full-font configuration into the 8 MiB bootstrap heap.** The
measured parsed-font live allocation alone is 19,011,464 bytes. See ADR0043 and
the allocation evidence below. This is a working raster API, not guest acceptance.

## Frozen API

```rust
use aluminos_font::Font;
use aluminos_scene::{Color, Content, Node};

let font = Font::embedded()?; // parse once, then reuse
let line = font.draw_line("Hello, café!", 20, Color::rgba(240, 240, 240, 255), 640)?;
let caret_x = line.metrics.caret_x("Hello, café!".len());
let selection = line.metrics.range_rect(7..12); // UTF-8 boundaries
let preedit_underline = line.metrics.underline_rect(7..12);
let node = Node { content: Content::Image(line.frame.freeze()?), ..Node::group() };
```

The fragment assumes the caller converts the two crates' error types; it is an
integration sketch, not a standalone executable. `Font::parse(&[u8])` is also
available **only for trusted TTF/OTF inputs**. `EMBEDDED_FONT` provides the pinned
bytes. The font and resulting Frame own their allocations; no host pointers or
font-byte lifetimes escape. Font is intentionally not Clone.

`draw_line(text, size_pixels_per_em, straight_rgba_color, viewport_width)` returns
`Line { frame, metrics }`. Frame is transparent premultiplied RGBA; its height is
font ascent plus descent rounded outward, with a pixel inset at top and bottom.
Baseline and one-pixel left inset are stable across the line. Glyphs use their
real bearings/advances and are cropped at the viewport, including negative
bearings. Coverage modulates alpha once; RGB is premultiplied by that alpha.
Overlapping ink blends source-over. Fontdue coverage begins at the glyph's top
left; its y-up bearing is converted relative to the returned baseline.

Metrics expose `boundaries()`, `caret_x(byte)`, `range_rect(range)` and
`underline_rect(range)`, plus `baseline` and `height`. Ranges are half-open UTF-8
byte ranges in the supplied string. Invalid, reversed or non-boundary offsets
return None. Empty ranges have zero width; the caller paints a caret at caret_x
with its chosen thickness. Logical positions extend beyond the viewport and must
be clipped by the parent. Empty text produces a transparent line and a boundary
at byte 0. Spaces advance without ink. Missing glyphs and controls are errors.

This is scalar left-to-right layout, without kerning, grapheme segmentation,
normalization, shaping, bidi, wrapping or ellipsis. CJK fallback is described below. Composed `é`
is supported as a real glyph; combining sequences are not promised equivalent.
The caller uses ui/text's existing shared IME/clipboard, assembles a display line
with preedit, and maps offsets to that line. This crate neither interprets nor
modifies editor state. Selection/caret/underline painting and scene placement
belong to the parent. Browser text continues through its own Skia/font route.

## CJK bitmap fallback

Embedded fonts prefer the existing DejaVu glyph whenever it exists. Otherwise,
a bounded static lookup selects the real glyph from AluminOS CJK Bitmap, derived
from GNU Unifont 18.0.01. The font data remains OFL-1.1, independent of the Rust
code license. [Source, licensing and format](../../resources/fonts/cjk/NOTICE.md).
`Font::parse` still uses only the supplied trusted font, without hidden fallback.

The table covers 29,349 assigned glyphs across U+3000–U+9FFF, U+F900–U+FAFF and
U+FF00–U+FFEF (see the generated record for the exact count). Unassigned upstream
placeholder glyphs are excluded; missing/out-of-range codepoints still error.
No rasterized glyph cache or outline parsing is used for fallback. The table adds
970,992 read-only bytes; the measured parsed-font heap remains 19,011,464 bytes.

Real 8/16×16 glyph bits are scaled nearest-neighbor to the selected 8..48 height.
At 16 pixels the raster is bit-exact. Wide advances equal the selected size;
halfwidth advances round outward. A line containing fallback has enough ascent
for the bitmap. UTF-8 positions, clipping, premultiplied color and source-over
use the same Frame and metrics contract as primary glyphs. Latin-only output is
unchanged. This is legible bitmap fallback, not smooth outline CJK, shaping,
combining-mark placement or supplementary-plane support.

[Focused evidence and actual preview](../../tests/cjk-font/README.md). Chinese
system text rendering is host-verified; guest/terminal pinyin remains pending.

## Limits and trust

- Font input: at most 1 MiB, trusted only. This byte limit does **not** bound parser
  allocation or make third-party parsing safe for hostile fonts.
- Line: at most 4096 UTF-8 bytes and 1024 Unicode scalars; 8..=48 pixels/em.
- Viewport: width 1..=4096, derived height <=128. Frame storage is at most 2 MiB.
- Glyphs: validated dimensions <=128 per side, bearings in -128..=128, finite
  advance in 0..=128. Line metric bounds are validated before allocation/raster.
- Boundary storage has at most 1025 entries. One glyph raster is live at a time;
  offscreen glyphs retain positions but skip raster allocation. There is no cache.
- Frame and boundary reservations report failure. Fontdue/parser/hash-map/raster
  allocations are not all fallible and retain the global allocator failure policy.
  The checks do not promise a universal heap ceiling for arbitrary trusted fonts.

Third-party fontdue, ttf-parser, hashbrown, allocator-api2, foldhash, equivalent,
core_maths and libm remain part of the trusted computation/allocation boundary.
The dependency lockfile pins the resolved closure. Disabling SIMD does not remove
all dependency unsafe code; e.g. fontdue's glyph lookup uses an internal transmute.
Our `forbid(unsafe_code)` applies to our library, not to dependencies. The optional
host allocation example alone has a small documented unsafe System-allocator
forwarder; it is not linked into the no_std library.

Primary references: [fontdue configuration/source](https://docs.rs/crate/fontdue/0.9.5/source/Cargo.toml),
[Font raster and metrics API](https://docs.rs/fontdue/0.9.5/fontdue/struct.Font.html).

## Verification and allocation evidence

All compilation/execution occurred on native Spark3, in isolated directory
`/home/crab/Projects/AluminOS-runs/font.tSOBA88O`. Toolchain:
`nightly-2026-10-26`. Every cargo invocation used `-j 8`. No local build/test,
ARM freestanding build, QEMU, guest run, commit or parent workspace edit occurred.

- `cargo test --test raster -j 8`: first failed for the absent API
  ([red log](evidence/red.log)); after implementation **3/3 passed**
  ([green log](evidence/green.log)). Tests cover real accented coverage,
  premultiplication/freeze, UTF-8 geometry, exact viewport crop, transparent
  spaces/empty text/zero-alpha, missing glyphs, controls, invalid fonts and limits.
- `cargo build --lib --target x86_64-unknown-none -j 8`: passed
  ([build log](evidence/x86-build.log)). [Features](evidence/features.log) exclude
  fontdue std/SIMD. The [target spec](evidence/x86-target.json) selects soft float.
  [Symbol evidence](evidence/soft-float.log) finds definitions in target
  compiler_builtins for all referenced float helpers. This is compile/symbol
  evidence, not a final kernel link or runtime floating-point acceptance.
- `cargo run --example allocation -j 8`: passed, reporting requested heap bytes
  ([allocation log](evidence/allocation.log)). Font live: **19,011,464**; parse
  peak: **19,041,872**. Font plus 640px sample line: **19,078,232**, draw peak
  **19,079,219**. Ten sequential 1024-scalar, 48px, 4096-wide line draws peak at
  **20,003,431**; each draw/freeze/drop releases its allocations and font drop
  returns to baseline. This is a measured workload, not proof of worst-case
  allocator use. It excludes allocator metadata, stacks and 759,720 embedded
  rodata bytes; the guest allocator's actual footprint may be larger.
- `cargo run --example preview -j 8`: exports the production raster as a PPM.
  [PNG preview](evidence/system-text.png) was converted losslessly from that PPM
  and visually inspected: readable `Hello, café!`, accented letters and digits.
  It is host raster evidence, not a screenshot of the guest or browser.

The parent needs a separate decision (for example a measured font subset,
a different real-font raster format, or a larger heap) before this route can be
used at bootstrap. No implicit font subsetting or heap increase was performed.
