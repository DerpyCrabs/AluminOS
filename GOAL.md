# Active goal: complete A2000 browser video and audio

Implement native HDMI/DP audio through A2000's passed-through HDA function, connect
the current Ladybird AudioServer, and verify A/V synchronization, pause, seek,
replay and tab closure. Qualify fullscreen hardware H.264 720p60 by completed
page scanouts, then several minutes of playback without growing delay, memory
usage or GPU hangs. Decoded video must remain on the GPU without CPU copies.

The selected physical output is HDMI/DP on A2000, not virtio-snd or host audio.
The HDA controller is already passed through; its native driver and the display
audio configuration are not implemented yet. The first implementation increment
is the safe command/response protocol in `drivers/hda`, tested on Spark. These
host tests do not establish hardware playback.

## Previous goal: Ladybird upgrade, rendering and hardware video

The November 2026 goal was to replace the January Ladybird, optimize and measure
A2000 presentation toward 120 FPS on HDMI 1280×720@120, and implement browser
hardware video decoding. The implementation and measured result are:

- Ladybird `51ef0d743ceca25863847f8cea208c1c6f7031ce`, selected at the start of the
  upgrade, runs the GPU desktop on Mind. Guest startup evidence identifies that
  revision. The normal runner and profile selectors require current manifests;
  old engine build stages and snapshot launchers are removed. Shared native
  libraries and historical evidence are not alternative browser engines.
- Page images, decorations and shell surfaces use retained GPU composition.
  Triple buffering preserves leases while allowing another render target;
  cache maintenance runs when idle, and background GC retirement yields between
  completed operations. In `mind/run.RIi7mgpG`, the 40-second 720p120 workload
  produced 4777 distinct page images in 4799 completed compositions, or 119.42
  image changes/s. The maximum device-clock interval was 16.67 ms. Strictly
  sustained 120 FPS was not achieved; this is a measured workload, not a promise
  for arbitrary pages or a physical-monitor frame counter.
- Native MediaServer H.264 decoding uses NVK and same-device Skia sampling.
  `mind/run.pnpfuQHo` passed two cycles including play, pause, seek, replay,
  completed-scanout pixel validation and GPU shutdown. The decoders produced
  523/522 frames with no CPU uploads. Coverage is a four-second 720p60 H.264
  High/B-frame silent clip displayed in a browser element; audio, arbitrary
  codecs and fullscreen video cadence are not qualified by this test.

The checked image remains on Mind at
`/home/crab/Projects/AluminOS-build/target/nvidia/gc-budget-fat`; kernel SHA-256:
`e7039ac84303291b85816582fdce92a052a0980fd9e8643f8f82f2f67776bd67`.
The VM was shut down after validation. Complete reports and raw traces remain
under ignored `target/remote-evidence/`; the [current port](toolchains/cxx/current/README.md)
contains build instructions, test commands and acceptance limits.

Full native application interaction and editor/IME integration remain unfinished;
component checks do not establish those broader capabilities. Follow-up work is
listed in [ROADMAP.md](ROADMAP.md).

Development constraints:

- Builds, executable tests and VMs run on Mind or the Sparks. The desktop hosts
  source editing, review, synchronization and Git commits only.
- Mind tests x86_64 with the A2000; the Sparks test aarch64 with a virtual GPU.
  Use the shared runner and preserve personal services and failed-run evidence.
- Completion requires full verification of the affected workflow on both
  architectures from the same changed sources; one-platform results are partial.
- Use `scripts/remote.sh`, existing build caches and bounded checks appropriate
  to the change. Read the latest linked report before another guest run.
- Driver code must be MIT; permissive BSD/Apache libraries are allowed. Preserve
  licenses and notices; do not copy incompatible driver code.
- Preserve the native ownership architecture. Avoid monitor-specific timings,
  unnecessary pixel copies and per-frame blocking waits.
