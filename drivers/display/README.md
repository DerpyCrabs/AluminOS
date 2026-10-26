# Safe boot display boundary

`aluminos-display` is a `no_std`, unsafe-forbidden crate shaped after
`drivers/serial`. It depends only on the path crates `aluminos-memory` and
`aluminos-scene`. It has no architecture cfg, hardware addresses, GPU protocol,
raw pointer writer, framebuffer slice, or ownership constructor.

`RawFramebuffer` copies the boot response's scalar fields. `ValidatedBootDisplay::new`
checks RGB model 1, 32 bpp, disjoint eight-bit channel masks, nonzero dimensions,
aligned base/pitch, row capacity, checked dimensions/size/address arithmetic, and
the exact 4 KiB page envelope. HHDM must be page aligned so VA/PA offsets agree.
The complete envelope must fit the supplied `PhysRange`. `page_mapping()` returns
that envelope as RW/NX `BootFramebuffer`; it does not insert or activate it.

The caller must derive the containing range from an authentic Limine
`MEMMAP_FRAMEBUFFER` entry. A `PhysRange` cannot prove its provenance. Copied
numeric validation is **not write authority**: the architecture owner must check
manifest overlap and exact coverage, actual cache state, and active mappings
before its unsafe handoff and one-shot borrowed display claim. This crate does
not authenticate that handoff or offer a way around it.

`DisplayInfo` has private fields and only geometry getters: `width() -> u32`,
`height() -> u32`, `pitch() -> usize`, and `shifts() -> [u8; 3]` in RGB order.
`DisplayOutput` exposes `info`, `cache_policy`, and `present(&mut self, &Frame)`.
Its private architecture implementation reports `CachePolicy::{WriteBack,
NonCacheable, WriteCombining}` from validated actual state. This enum is reporting,
not an input to validation or an authority token.

`present_words(info, frame, write)` requires exact dimensions and premultiplied
RGBA8, checking all visible RGB channels are at most alpha before any callback.
It reads source rows using the frame stride and calls `write(byte_offset, word)`
only for visible pixels using the destination pitch. Offsets are relative to the
framebuffer base and four-byte aligned; they are **not word indices**. RGB stays
premultiplied (composited over black), unused word bits are zero, and destination
padding receives no callbacks. The frame and its allocation are retained.
The backend owns volatile stores and completion/cache flushes; this formatting
helper promises neither publication nor tear-free scanout.

Errors are unit variants: `InvalidGeometry`, `UnsupportedFormat`, `Overflow`,
`OutsideFramebuffer`, `InvalidFrame`. Takeover, cache, and claim failures belong
to the architecture backend's error type.

## Focused verification

Integration tests cover geometry, address and size overflow, containing-region
edges, exact page mapping, overlapping/out-of-range masks, RGB/BGR/non-byte shifts,
source/destination padding, black composition, rejection before partial writes,
and repeated rendering/presentation with one owned frame and retained node.

Tests were first run against the empty library (expected unresolved API failure),
then passed on an isolated Spark2 checkout. Bare-metal library builds use
`x86_64-unknown-none` on Spark2 and `aarch64-unknown-none` on Spark3. No local build,
Spark1 access or VM execution is part of this crate's verification. The parent
owns workspace registration and architecture policy wiring.
