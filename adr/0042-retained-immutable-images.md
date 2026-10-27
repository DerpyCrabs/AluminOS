# ADR0042: Retained immutable image content

Status: implemented; source review required before guest integration.

## Context

Browser frames and system text surfaces need owned pixels in the retained scene.
The Group/Solid renderer cannot retain real raster output. Borrowed foreign
buffers would couple rendering to producer lifetimes and mutable state.

## Decision

`Frame::freeze(self) -> Result<Image>` consumes the existing owned RGBA8 frame.
It validates every visible pixel's premultiplied invariant (`r`, `g`, `b` <= `a`)
and rejects violations with `Error::InvalidPremultipliedPixel`. Failure consumes
the frame too. Padding is preserved but not validated or sampled. Zero-sized
frames are valid. There is no implicit format conversion or normalization.

`Image` privately holds `Arc<Frame>` and exposes only shared bytes and geometry.
Freezing moves the Vec without copying its allocation; cloning an Image or Node
shares storage. There is no thaw, mutable byte access, public Arc, raw pointer
ownership, or foreign lifetime cast. The producer must fill a new Frame for each
replacement. The last retained clone releases the frame allocation.

`Content::Image(Image)` paints at its native pixel size, with existing parent
translation, local/inherited clipping, and sibling ordering. CPU rendering reads
source stride independently of destination stride and blends premultiplied RGBA
source-over, rounding the attenuated destination with `(value + 127) / 255`.
Image RGB is not multiplied by alpha again. Content bounds do not clip children.
The Renderer trait and public scene traversal remain unchanged; backends can
inspect Image metadata and bytes through shared accessors. Group/Solid behavior
is unchanged. Content and Node retain Clone but no longer implement Copy.

## Integration boundary and verification

Callers fill `Frame::bytes_mut()` with owned, premultiplied RGBA, freeze it, then
insert or update a Node with `Content::Image(image)`. Native browser bindings and
text rasterization remain separate work; this change does not provide a browser
frame or claim guest acceptance. Font choice and window policy are unchanged.

Focused tests cover channel validation, zero extents, exact RGBA values, alpha
overlap, nested/screen clipping, source/destination padding, source immutability,
cheap clones, and release on replacement and subtree removal. Source review must
precede guest integration. Existing solid-content input captures remain applicable.

## Parent window integration

`Desktop::set_content(WindowId, Image)` consumes the immutable surface into a
retained child at body origin (0,36). The child clips to the body, below the
system title; replacing a surface preserves window identity, order and capture.
This is the same surface path intended for browser snapshots and text editors.
The parent added one focused pixel test before the API: Spark2 snapshot
`threads.1iGKvB/content-red.log` reports missing `set_content`; `content-green.log`
passes that new clipping/replacement test and the three existing window tests.
No guest bitmap/text claim follows from the host tests.
