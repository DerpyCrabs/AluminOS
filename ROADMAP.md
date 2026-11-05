# AluminOS roadmap

The [active goal](GOAL.md) has three unfinished outcomes:

1. Deploy the selected current Ladybird engine in the native desktop. The engine,
   services, resource bundle, shared font catalog and GPU primitives have focused
   guest qualifications. Frontend integration, real network/input wiring and
   matching frame/layout metadata still need end-to-end verification.
2. Measure and optimize actual presentation on A2000 at HDMI 1280×720@120.
   The January baseline has physically confirmed output and window movement;
   sustained 120 distinct browser frames/s is not established.
3. Implement hardware video decoding in the browser, including the decoder,
   native GPU submission, image ownership and presentation path. This is not
   implemented or qualified yet.

Use the [current engine recipe](toolchains/cxx/current/README.md) for exact pins,
checks, remaining integration work and evidence locations, and the
[A2000 operating guide](docs/vfio-a2000.md) for hardware runs. The USB-C
2560×1600@120 setup that lost signal is not an accepted target configuration.

The earlier ARM integration plans and accumulated milestone lists are retired.
Their historical text remains in Git; source tests, acceptance records and raw
run artifacts retain their own narrower scope. They are not current operating
instructions or proof of this goal's completion.
