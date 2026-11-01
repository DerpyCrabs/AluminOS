# Live audio observations

`audio_prefix.observe` reads a producer file once, saves the exact immutable bytes
and records the parser result or original exception under ignored run output.
Missing files have no parser input; diagnostic labels never qualify playback.

Before playback, `KnownPCM` contains measured frames (including zero), while
`Unknown` contains no frame count. Known PCM must remain an unchanged prefix;
Unknown uses a conservative raw-byte fence. Only newly observed PCM may satisfy
the unchanged format, duration and full waveform checks. Fresh native completion,
request/render and close proofs are still required. Invalid completed native
retirement is terminal; missing completion remains bounded pending.

Run `python3 -B tests/desktop-ux/test_audio_baseline.py` and
`python3 -B tests/desktop-ux/test_audio_prefix.py` on the assigned remote runner.
Raw snapshots and failed runs belong under `target/` or `artifacts/`.
