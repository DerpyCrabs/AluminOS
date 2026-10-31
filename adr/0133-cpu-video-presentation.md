# ADR 0133: Separate CPU video presentation candidate

Status: implementation authorized by the user on2026-10-31; candidate unaccepted.

The pinned CPU port decodes H.264 frames into YUVData, but its non-Ganesh
ImmutableBitmap never obtains a raster SkImage. The existing CPU display-list
path therefore draws no video. The user authorized a source-level presentation
port in a new candidate, while retaining decoders, scheduling and browser
behavior. GOAL.md records this exception to archive identity; the implementation
wrapper ban remains in force.

The first port changes only LibGfx's ImmutableBitmap.cpp archive member and adds
an included CPU presentation helper. On non-Ganesh builds, create_from_yuv
materializes a normal immutable BGRA raster. It consumes the existing typed
planes, normalized sample representation and Skia YUV colour-space selection.
Skia supplies the conversion coefficients. Centered chroma reconstruction uses
the same subsampling factors, clamped bilinear sampling and pixel centres as
the pinned GrYUVtoRGBEffect; odd extents do not change those factors. The
existing CICP colour-space mapping is also used for the resulting raster.
Ganesh creation retains its existing path.

YUVData remains owned through the complete copy; the returned bitmap owns its
raster bytes through the existing ImmutableBitmap construction. There is no
new worker, decoder, scheduling callback, symbol wrapper or borrowed frame
buffer. The current output is8-bit BGRA; HDR display parity is not claimed.

Preparation compiles a separate source copy using authenticated closure flags
and compiler4060e277. Packaging retains the original candidate, compares every
archive, bridge and resource, and compares every LibGfx member occurrence in
order, including duplicate names. Only ImmutableBitmap.cpp.o may differ.
Parent source/audit records remain historical evidence; the new audit records
the presentation override and stays incomplete/unaccepted. The candidate is
explicitly selected and does not replace a default or weaken the existing
closed desktop-media profile.

ARM controls use matrix objects extracted from the pinned Skia archive and
exercise limited/full ranges, primary colours, centred chroma, odd extents,
padded rows, normalized16-bit samples and clipping. Four deliberate conversion
faults are rejected. The production member compiles with its exact ARM flags,
and the existing candidate freezer accepts the independently packaged bundle.
These checks do not prove browser rendering.

The first real ARM pair now renders four ordered phases on the CPU candidate,
with no video on the original. An initial ordinary host-RGB reference failed;
its colour defaults differ from the pinned unspecified-CICP presentation policy.
An independently decoded YUV reference applying that original policy matches
the actual candidate's four sampled RGB positions in every phase with zero
error, under a stricter3-level limit. Reversed/static real captures and the
original candidate reject. Both original failures remain archived. This is
sparse presentation evidence, not whole-frame, frame-rate or AAC waveform
acceptance; no candidate or decoder change was made to obtain the replay.

Before promotion, require an actual YUVData-to-ImmutableBitmap raster gate,
real decoded MP4 motion with independently checked colours/frame order, the
retained black-video negative, unchanged audio decoding/PCM evidence and
affected browser regressions. Broader formats, HDR and full combined lifecycle
remain separate qualifications. Commands and raw locations are in
toolchains/cxx/cpu-video/README.md.
