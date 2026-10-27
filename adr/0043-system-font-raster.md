# ADR0043: Bounded real-font system text raster

Status: implemented and host-tested; **blocked for 8 MiB bootstrap integration**.

## Decision

Introduce standalone `ui/font` for real single-line system text raster output.
Use pinned unmodified DejaVuSans.ttf from fonts-dejavu-core 2.37-8 (759720 bytes),
SHA-256 `ae7b7855e115a5966d8b1b3f80f254ccc117ec86f9965e202ee2940453837280`.
The actual asset and original Debian copyright/license file live in
`resources/fonts`. Use established fontdue exactly 0.9.5, default features off,
only `hashbrown` on; its no_std dependency closure is locked in ui/font/Cargo.lock.
No synthetic glyphs, host font lookups or browser-font replacement are introduced.

`Font::embedded()` / trusted-input `Font::parse()` parse once. `draw_line` returns
an owned scene Frame and byte-boundary metrics; callers freeze the Frame into
ADR0042 Image nodes. Raster output is premultiplied RGBA, with actual glyph
coverage, bearings and advances. Scalar left-to-right layout is explicit: no full
shaping, bidi, kerning or grapheme promises. Existing ui/text owns IME/clipboard;
parent assembles preedit display text and maps its byte offsets. Returned caret,
range and underline geometry use the supplied string and do not mutate editing
state. Scene placement, decoration and guest wiring remain parent-owned.

Bound input bytes/scalars, font size, viewport, glyph dimensions and metrics.
The [crate contract](../ui/font/README.md) specifies exact limits and failure
behavior. Production library forbids unsafe; third-party unsafe and allocator
behavior remain explicitly trusted. Font bytes must be trusted. A 1 MiB font-byte
limit is not a hostile-font sandbox or a hard allocation ceiling. Third-party
allocation failure can follow the global allocator policy.

## Bootstrap blocker

Isolated Spark3 native-host allocator measurements with the real full font found
19,011,464 live requested heap bytes after parse, 19,041,872 parse peak, and
20,003,431 peak across ten sequential maximum-scalar/size/width line draws.
Per-line allocations and the parsed font release on drop. Measurements exclude
allocator overhead, stacks and embedded rodata, so they cannot justify an 8 MiB
bootstrap integration. Parent was informed before wiring. A separate measured
memory decision is required; neither heap expansion nor font subsetting is
silently part of this change.

## Evidence and scope

[Red/green host tests, allocation report, raster preview, feature tree and x86
compile/soft-float symbol logs](../ui/font/evidence/) are retained. Three focused
host raster tests pass. The actual no_std x86_64-unknown-none library compiles;
all observed soft-float helper references have definitions in target
compiler_builtins. No final guest/kernel link or runtime claim follows from that.
No ARM freestanding build, QEMU, local build/test or parent workspace change.
Source review and the heap decision precede guest integration. Browser rendering
continues to use real Skia/fonts independently.
