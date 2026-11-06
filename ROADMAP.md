# AluminOS roadmap

The [active goal](GOAL.md) has three unfinished outcomes:

1. Complete native application integration with the deployed current Ladybird
   engine. GPU desktop startup, HTTPS pages, input and ordered shutdown have
   end-to-end checks. Application profile/HTTP routing has component coverage; full application
   interaction and editor/IME integration remain unfinished.
2. Measure and optimize actual presentation on A2000 at HDMI 1280×720@120.
   HDMI 720p120 mode is physically confirmed. The current engine follows the
   selected output's refresh rate; sustained 120 distinct browser frames/s is
   not established.
3. Broaden browser hardware video qualification. Current MediaServer H.264
   decoding through NVK and same-device Skia sampling passed two browser cycles
   with pixel validation (`target/remote-evidence/mind/run.Xe8g18VB`). This covers
   a four-second 720p60 H.264 High/B-frame silent clip, not arbitrary video, audio or long playback.

Use the [current engine recipe](toolchains/cxx/current/README.md) for exact pins,
checks, remaining integration work and evidence locations, and the
[A2000 operating guide](docs/vfio-a2000.md) for hardware runs. The USB-C
2560×1600@120 setup that lost signal is not an accepted target configuration.

The earlier ARM integration plans and accumulated milestone lists are retired.
Their historical text remains in Git; source tests, acceptance records and raw
run artifacts retain their own narrower scope. They are not current operating
instructions or proof of this goal's completion.
