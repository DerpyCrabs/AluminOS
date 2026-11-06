# HDA DMA ownership

Original MIT implementation from Intel High Definition Audio Specification 1.0a,
sections 3.6–3.7, 4.4 and 7.3:
https://www.intel.com/content/dam/www/public/us/en/documents/product-specifications/high-definition-audio-specification.pdf

This crate owns protocol state only. It grants no PCI, MMIO, DMA or interrupt
authority. A hardware adapter must retain those owners through a completed stop,
publish CORB writes before updating CORBWP, and acquire RIRB writes before reading.
Only one verb may await a response. A failed publication, timeout, controller
memory error or RIRB overrun poisons the command session; a late response cannot
be assigned to another request. New state requires a completed hardware reset.

The adapter must service responses before a full ring lap; hardware FIFO-overrun
status does not prove software kept up with the RIRB. Controller initialization
disables unsolicited delivery, resets the link, waits for codec enumeration and
starts the largest supported CORB/RIRB rings. The authenticated NVIDIA adapter
selects a self-clearing CORBRP reset; other adapters retain the explicit
assert/clear handshake. Both paths require the final pointer readback to be zero. The transport supplies checked
register access, DMA barriers and a monotonic clock. Ownership is returned only
after command DMA and any configured PCM engine stop; failure or accidental drop quarantines it.
The native adapter claims the GPU’s audio sibling through the retained PCI
bridge, resets HDA before sizing resources and enables DMA only after installing
fresh rings. Codec enumeration discovers audio groups, converter formats, pin
capabilities and short/long connection lists with range expansion. Display/ELD routing is matched by exact HDA byte readback of the monitor-derived
ELD, including the display owner’s port identity. The PCM core configures a GCAP-discovered output stream and immutable cyclic BDL
for stereo signed 16-bit/48 kHz. It retains all DMA owners until RUN clears and
stream reset completes. Link-position accounting extends LPIB across wraparound,
rejects ambiguous missed laps and never counts FIFO prefetch as played samples.
The native adapter retains separate BDL/sample allocations and programs a
capability-checked converter selected from the matched pin's connection list.
HDMI stereo routing verifies converter format/tag, pin state and packet readback.
A one-second silent native probe recycles periods, measures link progress and completes stream reset;
it does not establish audible output or browser integration. DP packet formatting
remains pending. AudioServer uses the retained HDMI route through the native
PlaybackStream adapter. The cyclic PCM producer only
recycles complete retired periods, keeps a FIFO plus one-period copy margin and
checks it again after copying. A missed deadline stops the stream and invalidates
the run; this detects scheduling loss, rather than guaranteeing glitch-free audio
during arbitrary CPU/VM stalls. No DMA-backed Rust slices escape to the mixer.

Run `cargo test -p aluminos-hda` on Mind/Spark. Tests cover both verb formats,
one-request admission, independent unsolicited events, failure isolation and
wraparound for all three specified ring sizes. Controller transport tests also
exercise reset timing, DMA publication/acquisition, independent ring sizes,
address rejection and retention of owners after failed shutdown. They are
protocol tests, not hardware acceptance.

A2000 command transport and topology passed two native cycles in
`target/remote-evidence/mind/run.AkfqTdwG/summary.json`: eight widgets, four
pins and four digital converters. The stricter topology validator was replayed
on those saved cycles on Mind; its receipt is
`mind:/home/crab/Projects/AluminOS-build/target/ladybird-upgrade/hda-topology-replay.json`.

EDID-derived ELD publication and pin matching passed both native cycles in
`target/remote-evidence/mind/run.Jxn7kQUO/summary.json`. The saved-output validation
receipt is `target/ladybird-upgrade/eld-replay.json`; neither run transmitted PCM.

Native silent PCM passed both cycles in
`target/remote-evidence/mind/run.ABiUUuVw/summary.json`: two ELD-bound HDMI
outputs, approximately 12,000 link frames per 250 ms, checked against 48 kHz,
with converter/packet readback and completed DMA stop. Reproduce through
`scripts/remote.sh run --target x86_64 --case nvidia --timeout 120`.

Continuous refill passed both cycles in
`target/remote-evidence/mind/run.bew7Angn/summary.json`: each HDMI output carried
approximately 48,000 link frames in one second with 46 recycled periods and
completed stop. Driver regressions: `target/ladybird-upgrade/pcm-stream-tests.log`;
host validator: `target/ladybird-upgrade/pcm-stream-host-tests.log`.
The repository-wide architecture check still reports unrelated existing failures;
`target/ladybird-upgrade/pcm-stream-arch-check-final.log` contains the full result.

Retained-display HDA survives initialization and two PCM restart cycles, then
stops before display/firmware teardown: two hardware cycles passed in
`target/remote-evidence/mind/run.Bbg9f50C/summary.json`. The browser kernel now
installs a CPU0 worker backend with non-reused session authority and explicit
retirement; its exported clock includes played and next-submission frame positions.
Session regressions are in `kernel/src/audio_session.rs`, run through the
architecture test crate.

The current Ladybird PlaybackStream consumer passed pause, seek, replay and
document retirement in `target/remote-evidence/mind/run.YHsi3cq5/summary.json`.
One continuous 180-second H264/AAC stream passed device retirement, GPU scanout
and bounded observed memory checks in `target/remote-evidence/mind/run.U5ddFkWg/summary.json`.
It decoded 10,800 frames; the measured fullscreen interval contains 10,798
distinct completed scanouts and 600 frames in every steady ten-second window.
Software-observed A/V lag p95 is 31.01 ms, with median drift of -1.47 ms.
Heap, mapped-memory and VRAM observations remain bounded; managed physical
memory shows recurring allocation/reclamation within about 1.2 MiB after startup.
These are finite-run results, not an unbounded leak guarantee or acoustic latency.
HDMI source mute and sink AVMUTE must be cleared in addition to enabling HDA.
Physical sound was confirmed by the user with that fix in
`target/remote-evidence/mind/run.PDicpqwD/summary.json`; the separate human report
is `target/ladybird-upgrade/hdmi-audio-unmute-physical.json`.
This confirms audible HDMI playback, not physical A/V latency or DP audio.

The A2000 browser profile uses fresh KVM wall-clock pairing. Its earlier
launch-stamp clock expired after 450 seconds and caused libc timer reads to fail.
`target/remote-evidence/mind/run.VNIJYePQ/summary.json` verifies playback continuing
beyond 480 seconds; `video-clock.json` in its cycle records fresh clock samples
and subsequent GPU publications. Replay with `video_clock.verify` from
`tests/desktop-ux/video_clock.py`; the checks reject stale time, missing boundary
evidence, stopped rendering and browser failure.
