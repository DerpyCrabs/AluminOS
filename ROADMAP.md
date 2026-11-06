# AluminOS roadmap

The Ladybird upgrade, A2000 rendering optimization and H.264 acceleration results
are recorded in [GOAL.md](GOAL.md). Remaining work must retain those measured
limits rather than treating the display's 120 Hz mode as 120 browser frames/s.

1. Diagnose the remaining occasional repeated page frames. The verified
   40-second 720p120 workload reaches 119.42 image changes/s with a maximum
   16.67 ms interval; sustained 120 distinct frames/s remains unproven.
2. Qualify full native application interactions and finish editor/IME integration.
   Profile/HTTP routing has component coverage, not full application acceptance.
3. Broaden hardware-video coverage to longer playback and fullscreen cadence;
   integrate and qualify browser audio. The current accepted H.264 test uses a
   four-second 720p60 High/B-frame silent clip and checks pause, seek and replay.
   It does not establish arbitrary-codec compatibility.

Use the [current engine recipe](toolchains/cxx/current/README.md) and
[A2000 operating guide](docs/vfio-a2000.md). The unstable USB-C 2560×1600@120
configuration is not an accepted target; HDMI 1280×720@120 is physically confirmed.
Earlier milestone plans are historical evidence, not current operating instructions.
