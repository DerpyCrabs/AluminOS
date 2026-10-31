# Explicit combined media qualification

Use the separate [desktop/media profile](../../board/qemu-virt/browser-desktop-media-profile.md)
with its exact normalv6 object, original77 closure inputs, private QEMU and1CPU8GiB.
These tests do not change the browser implementation, pins or default/demo.

`audio_oracle.py SERIAL REQUESTS WAV` requires the real Derp resolve/metadata/media
requests, one nonzero native worker at48k stereo, complete192480-frame device
retirement and383360 nonzero samples from the fixed four-second `arm-tone.wav`.
The independent44100Hz host capture must retain152000–159000 audible opposite
stereo frames at440Hz. This is scoped audio evidence; rendered controls, video
and window lifecycle require their own actual guest gates.

Run on the allocated ARM runner:

```
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/test_audio_oracle.py
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/test_video_oracle.py
python3 tests/desktop-media/prepare_video.py target/media-fixtures/motion01 \
  --encoder /absolute/private/ffmpeg --audio /absolute/own/media/arm-tone.wav
python3 tests/desktop-media/video_oracle.py GUEST_DIRECTORY \
  target/media-fixtures/motion01/decoded.rgb
```

The preparer encodes32 real320x180 H.264-baseline frames with AAC audio, then
independently decodes the result. Four ordered color phases and a moving square
separate the video from a static poster. It preserves intermediate inputs,
commands, encoder/input hashes and failed data, refuses existing output, and
writes only under root target/ or artifacts/. Supply the encoder's private
library path in its environment. No encoder is installed in the guest.
The video oracle requires three distinct ordered phases in actual QMP scanouts,
using the measured720x405 video rectangle at48,126. Unit-test synthetic scanouts
verify the oracle only; they grant no guest video acceptance.
Both oracle control suites are included in the normal xtask host-test pipeline.

Parent review independently runs all seven controls on ARM, replays the actual
four-second WAV and checks all36 real MP4 scanouts against the independent
decoded reference. Audio passes and video correctly rejects no observed phases.
Raw review data stays under ignored
target/parallel-arm-integration/desktop-media-oracle-review/.

## Spark1 checkpoints

Dedicated tree: `/home/crab/Projects/AluminOS-platform-d72254c1`.
Real audio run `target/xtask/logs/run-1793408100835660209-188492/` uses main9968186.
Physical launcher and one file-row click create native view4. Real metadata/media
requests succeed; worker109 retires the full fixed source. Independent WAV:
176841 total frames,155680 audible, stereo cancellation error1, half-period50.0.
The fresh final capture visibly shows `arm-tone.wav` and0:04/0:04 with play control.
The executable audio oracle passes. Seven waveform controls and malformed native
identity/format/order/counters/requests are rejected. A deliberately weakened
extent checker accepts short/lost-start/extra-clip controls and fails the suite.
Four audio and three video oracle tests pass on ARM. The preparer and independent
32-frame decode pass; reuse of its existing directory is rejected unchanged.

Real video run `target/xtask/logs/run-1793408297113234599-206127/` physically opens
`arm-motion.mp4` in native view4 through Derp. Host media GET200 and native AAC
PCM complete193440 frames/nonzero384075. Every playback capture has black video;
the actual video oracle correctly fails with no observed phases. **Video remains
red.** The host fixture hashes and decode live under target/media-fixtures/motion01/.
Local logs/captures and the physical probe command/scripts remain under ignored
artifacts/platform/combined-{audio,video}-open*/ and artifacts/platform/desktop-media-*.

## Exact CPU presentation gap

The accepted liblagom-gfx.a hash is
`1c70439d6d5009cd7830ef9ca6bc2dab3c2eb8b9a858686c64e8fef786d86deb`.
Its strong create_from_yuv stores planes with null SkImage. Its44-byte strong
ensure_sk_image CPU implementation only checks whether SkImage already exists;
ARM disassembly agrees. FFmpegVideoDecoder supplies genuine decoded YUV planes,
and DisplayingVideoSink preserves upstream timing. DisplayListPlayerSkia's
raster path passes that null image to Skia; it has no public conversion callback.
The source's GPU branch requires GrDirectContext and TextureFromYUVAPixmaps.
The accepted Skia build disables Ganesh, Graphite and GPU backends. Its
fDisableGpuYUVConversion option belongs to GPU codec-backed image generation;
it falls back to that codec's getPixels, and is unreachable from this planar
video image. Public color-matrix helpers alone do not repair this call chain.

No strong-symbol/link wrapper, alternate decoder/converter, synthetic display,
engine archive change or new candidate is implemented. A CPU-port correction
requires an explicit source-level reachable presentation path in LibGfx and a
new reviewed liblagom-gfx.a candidate; if made lazy, the null-context raster
caller in LibWeb also needs adjustment. Selecting and reviewing the upstream
conversion implementation is still required before such a candidate is built.
Video remains a separate open combined gate. Scoped audio controls and actual
close/reopen/device handoff are recorded below.

## Real Derp audio controls

With the same profile environment and own backend containing the four prepared
files (colors, motion, notes, tone), run:

```
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/run_audio_controls.py \
  artifacts/combined-audio-controls --timeout 120
python3 tests/desktop-media/audio_oracle.py SERIAL REQUESTS WAV --lifecycle
```

The physical probe uses only QMP input: launcher, Derp tile, tone row, pause,
resume, then replay. It retains separate paused and both completed captures,
requests a fresh scanout and acknowledged quit, and records scope flags false
for video and window lifecycle. The fixed measured file row/control coordinates
are specific to this1024x768 acceptance fixture, not general app automation.

Actual Spark1 run `target/xtask/logs/run-1793408829704053088-240198/`, frozen at
8cb3820/c8bf64b, passes the three-pair cumulative PCM and two-source WAV oracle.
One worker221 produces38880/38880/77630,192000/192000/383360 and
384480/384480/766720 submitted/completed/nonzero counts. Independent WAV:
353241 frames,311360 audible, cancellation error1, half-period50.0. The paused
capture visibly has a partial seek position and play control; both subsequent
fresh captures visibly show0:04/0:04. Raw controls, screenshots, serial, WAV and
probe result are retained under artifacts/platform/combined-audio-controls01/.
Seven audio tests now include order, worker identity, incomplete retirement,
one-source/lost-source/extra-source controls. Existing standard xtask
registration runs these additional cases automatically. This accepts only the
scoped real app audio controls, not video or native window close/reopen.

## Real audio close/reopen and device handoff

This gate uses the immutable SHORTCUTS-ONLY frontend snapshot (source07dee6a),
not the pre-shortcut launch03 snapshot or later paste overlay. Its66-file
provenance SHA is62526b78d6160a8b303f2c0b7ab8abe8155586b936b290695efe41fd5a1e54ef;
served index-QGa2y46R.js SHA isac7f4c7c6bd240c827bff25e342d6597fc7d951be4d3c1c018847479a16f3ba2.
Own backend keeps the earlier snapshot under target/desktop-media-backend/snapshots/launch03/.
Handoff01 with that old snapshot correctly failed to trigger Ctrl+W; it is a
frontend/input negative, not a retirement or audio regression.

With the profile environment, own backend and four media inputs, run on ARM:

```
python3 tests/desktop-media/run_audio_handoff.py artifacts/audio-handoff --timeout 120
python3 tests/desktop-media/handoff_oracle.py SERIAL REQUESTS WAV RESTORED_PPM FINAL_PPM
python3 tests/desktop-media/test_handoff_oracle.py
```

Actual handoff02 uses frozen main62e21eaf, including reviewed retirement6a208f9:
`target/xtask/logs/run-1793409800954704877-299686/`. Physical Ctrl+W during playback
cancels view4 Fetch roots, collects the view, discards/retires/closes worker170,
crosses the FIFO retirement barrier and closes the window. Fresh restored root3
pixels match the real retained body/overlay. Physical Ctrl+Shift+T reopens SAME
AppWindowId3 with FRESH ViewId5. Worker1386 then plays the entire host WAVE.
The old discard reports pending0; the prior separate pending1 diagnostic retains
its distinct scope and is not inferred from this run.

The executable gate requires both actual host media GETs, ordered cancellation,
collection/FIFO/close/reopen, distinct positive workers, complete device counters,
real retained/scanout matches and the final play control with fully advanced seek
track. It passes actual51840 old frames/nonzero103506 plus192000 new frames/
nonzero383360. Independent44100Hz stereo output:224028 total frames,197713 audible,
cancellation error1 and50.0 half-period. The audible bound includes the partial
old source and full new source with2% resampling/discard tolerance. Restored
library and reopened player0:04/0:04 captures were also visually inspected.
Raw helper/control/HTTP/serial/WAV/captures remain in ignored
artifacts/platform/combined-audio-handoff02/ and the frozen run above. Standard
xtask host checks include the three handoff controls separately from seven audio
and three video controls. Video and full combined acceptance remain false.

The complete standard ARM host suite (`cargo +nightly-2026-10-26 xtask host-test
--target aarch64`) passes at36813f6 plus this handoff checkpoint, including
the registered7audio/3video/3handoff controls. The actual paused-capture
substitution is rejected; raw suite and negative logs stay under ignored
artifacts/platform/desktop-media-handoff-*.log. No guest rerun is inferred from
a documentation-only rebase.

Parent review additionally requires old audio discard/end/close after view
cancellation and before its FIFO barrier and native removal. The old checker
incorrectly accepts worker-close moved after the barrier/removal; the added ARM
regression fails before the fix, then all four handoff controls pass. The actual
handoff02 also passes this stricter ordering, waveform and restored/final raster
checks. Parent matches seven frozen native source hashes and inspects both
captures. Raw review: ignored
target/parallel-arm-integration/desktop-media-handoff-review/.

## Combined native app output-mode gate

The tests-only `run_modes.py BOOT NEW_IGNORED_OUTPUT` replays an authenticated
completed browser-desktop-media image. It keeps its kernel, resources, frontend
and media inputs, copies only the prelaunch clock scalar into a new read-only
FAT, uses the frozen pinned pristine VARS template, and records owned QMP/VNC
sockets, independent scanouts and a separate WAV. Its QEMU/firmware/ROM/slirp
identities must match the closed combined contract. Use the same owned31983
backend and authenticated SHORTCUTS-only66-file frontend/four-file media list.
The initial `/desktop` remains browser view1; physical launcher input creates
Library view3, and opening the tone creates fresh audio view4.

```
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/test_mode_oracle.py
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/run_modes.py \
  target/xtask/logs/run-1793409800954704877-299686/aarch64-browser-desktop-media-1793409845447678181-299686 \
  artifacts/combined-modes
python3 tests/desktop-media/mode_oracle.py artifacts/combined-modes
```

The gate requests800x600,1280x720,640x480,1024x768 through real VNC
SetDesktopSize. Each requires a new guest mode acknowledgement and actual QMP
pixel dimensions, the latest native app body proof and a new shell output proof,
plus native source viewport agreement with measured chrome/content geometry.
Unchanged retained body content may reuse its latest proof on output growth;
a newer mismatching publication prevents fallback to older matching pixels.
The40px panel may hide4px of content below the36px native title. The oracle
accounts for that overlap instead of mistaking visible440px for native444px.
After all four modes, physical input must open the real tone in a fresh native
media view; actual resolve/metadata/media requests, complete native PCM and an
independent full four-second opposite-stereo440Hz WAV must follow. Before spawn,
the host listing must contain the exact four files and two virtual rows; a
three-file library would put the tone click on blank space. The final scanout
must match the latest media body and shell, with the existing independent
completed-player pixel check; PCM completion alone cannot end the test. Actual
acknowledged QMP quit, no pause/resume intervention and exit0 are required.
These are sampled retained-source/scanout comparisons, not every-pixel equality.

Viewport proof is `Shell viewport view=N width=W height=H`, read from public
Page::window_size after acceptance. A padded or retained surface allocation is
not a viewport observation. Capture replay ends at serial_checked_end, the exact
serial string checked with that capture, rather than a later mode request.

Six ARM controls pass. Retained-content growth first fails the original oracle,
then passes; a quit reply moved before its request also fails before ordering
was enforced. Controls reject wrong view/viewport, stale or changed sampled
pixels, missing mode acknowledgement, truncated rasters, wrong host media,
missing/short PCM, absent physical input, pause and missing/reordered quit.

Actual Spark1 replay `artifacts/platform/combined-modes03/` uses exactly the
accepted62e21 handoff02 image above. Native Library view3 is physically launched,
ready and matched to scanout.800x600 and1280x720 pass.640x480 has a genuine output
acknowledgement and matching fresh source/scanout pixels, with a720x484 backing
surface and measured640x444 native content. Its original oracle rejected those
sizes on capture mode-640x480-097.ppm. Parent review subsequently identified that
allocation equality is insufficient viewport evidence: padded stores are valid.
The frozen run lacks a public Page observation and cannot satisfy the corrected
oracle. Original executed helper/oracle, manifests, copied FAT,
pristine-VARS provenance, QMP transcript, HTTP logs and captures are preserved.
The failure exits0 through acknowledged owned QMP quit. Initial01 is a harness
identity error;02 is the corrected retained-proof growth false negative. Both
are retained separately and grant no guest acceptance.

This is a scoped red against the old native multiview resize path, reported to
the shell owner. The parent independently confirms the current path queues only
the primary resize. No shared owner/input/mode or engine code is changed here.
Do not repeat the unchanged guest until the all-view resize fix is available.
The mode-only fix now queues all live producers, preserving keys and retrying
Busy resizes. Parent independently matches five frozen native source hashes and
replays all four actual mode-only57 captures with the true Page observations:
720x484,720x484,640x444,640x444. Pristine firmware, ordered owned quit and exit0
verify; the640x480 Library scanout was inspected. Source/runtime evidence is in
the browser-shell README; parent output is ignored
target/parallel-arm-integration/desktop-media-mode-review/guest57/.

Eleven strengthened ARM controls pass, including padded backing, stale/missing
Page observations, exact capture partitions, wrong fixture layout, latest-media
body/Ended checks and exact host status tokens. The previous allocation oracle
fails the new positive and negative controls. The complete ARM host suite and
integrated kernel/eight-object check pass. This does not qualify the final
helper's full positive media branch: new audio view, actual post-mode PCM and
rendered player still require a fresh correctly provisioned guest. Existing
panel/title overlap is also separate layout work. Video/full acceptance stays
false; original failure data remains preserved.

## Cascaded player geometry and actual04

Fresh Spark1 run04 uses reviewed cf1bce17, frozen at
`target/xtask/logs/run-1793415488402221919-628153/`, child
`aarch64-browser-desktop-media-1793415538079396701-628153`. All four modes pass
with true Page viewports and exact capture tails. Subsequent physical input
opens native App3/View4; worker139 retires192000frames/nonzero383360. Independent
WAV:176400 stereo frames,155680 audible, cancellation error1, half-period50.0.
Real resolve/metadata/media requests and ordered owned quit pass. The original
helper result remains false: its imported handoff checker assumed the original
wide-window control positions. Actual04's valid cascaded content is(16,52,608,412),
and its Ended controls are visibly reflowed:0:04/0:04, full seek and play triangle.
Panel/title occlusion is separate shell layout work and is not fixed here.

The bounded `ended_player.py` uses the actual Page viewport and complete native
content bounds, latest nonempty64+ body AND overlay proofs, then four small
exact rendered glyph/icon/thumb references. The unmodified frontend's original
720x484 expanded and actual04's608x412 standard placements are independently
measured; the four RGB crops are byte-identical, with no guessed scaling.
The named consumed fixtures contain2892 positive bytes and2100 authentic
paused/partial/playing-control bytes. Their README/catalog record source CSS,
frontend and raw capture hashes. Loading, wrong viewport/view, newer empty
proofs and changed crop pixels also fail even with coherent new body hashes.
Unsupported player extents fail closed rather than guessing a position.

ARM11 controls fail before the correction and pass after it. The current checker
accepts actual04's final rendered player on independent offline replay, while
its historical JSON/failed wait remains unchanged. That replay uses the complete
retained serial; it invents no missing exact successful final-capture tail.
One affected live predicate run is needed to record that successful tail through
the full helper. The helper now freezes/hashes its new checker and positive RGB
fixture dependencies beside the executed helper/oracle. Video/full-case flags
remain false throughout.

### Affected live helper05

The corrected verifier's affected live replay passes on Spark1:

```
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/run_modes.py \
  target/xtask/logs/run-1793415488402221919-628153/aarch64-browser-desktop-media-1793415538079396701-628153 \
  artifacts/platform/combined-modes05
python3 tests/desktop-media/mode_oracle.py artifacts/platform/combined-modes05
```

This reuses the authenticated cf1 image; no native/frontend rebuild or change
is inferred from the verifier correction. All four modes pass, followed by
physical input creating native audio View4 and worker159 retiring192000frames/
nonzero383360. The independent WAV again has176400frames/155680audible/error1/
half-period50.0. The fresh final608x412 player passes latest128-sample body and
448-sample overlay, true Page/content geometry and all four exact Ended crops.
The successful wait records its exact final serial cutoff. Ordered QMP quit,
exit0 and the standalone complete qualifier pass. Video/full-case flags stay false.

Raw output, executed helper/oracle/dependencies, complete source/capture hashes
and fresh-VARS/clock provenance are in artifacts/platform/combined-modes05/.
Its review-proof.json records the seven frozen native source hashes, exact
capture partitions and only-copied-boot-time FAT delta. Its frontend manifest
confirms the unchanged authenticated66-file SHORTCUTS-only JS/CSS snapshot.
Final PPM SHA256 is49f76b138e98040af1b3f1a353a9a2311fa8b07b1277dad14090476723e91935
(identical rendered output to04); WAV SHA256 is
9bdd7a8d510fd3a024c56d23d389a996b29afc3726b715c412e6047e3de83ff0.
Full ARM host-test and its registered11 oracle controls pass. Original04's
false result and all earlier negative data remain unchanged. Panel/title
occlusion, video and full combined lifecycle remain separate open gates.

Parent review independently authenticates both original Ended captures and the
paused/partial/playing crops against the consumed RGB fixtures, plus the unchanged
AudioViewerPane source hash. Eleven ARM controls pass. The parent downloads05's
four mode captures, final image, WAV, serial/HTTP/QMP and provenance, checks their
manifest hashes and seven frozen native source hashes, and runs the complete
qualifier independently. It reports all four Page/viewports, worker159's complete
PCM,155680audible samples, exact completed-player crops and clean owned quit.
The final image is byte-identical to the independently inspected04 Ended render.
Review output stays under ignored
target/parallel-arm-integration/desktop-media-mode-review/{geometry,guest05}/.
This is the combined mode-to-audio scope; it does not waive the remaining
layout, lifecycle, input, video or app-parity gates.
