`audio_qmp_peer.py` is a deterministic host protocol peer for delayed/stale/final
media raster acceptance tests. It is not guest or media playback evidence.

`native-tone.flac` is a deterministic8805-byte test input: the exact0.5s,
48000Hz/stereo/S16 PCM produced by `https_fixture.native_audio_tone()`, losslessly
encoded with reference flac1.4.3 using `--no-padding --no-seektable -8`.
SHA256: `51104a15781dfb224d11c34f1d0c1466c7292ebdd5540212b56637bd417ef1e6`.
Two independent encodes matched; decoding with the ARM reference tool reproduced
all96000PCM bytes. The ARM encoder binary SHA256 was
`03870345b778b147c9b8763cde367881130620804a2d2324a71303a10fb8fc94`.
Its private extracted packages and generation/roundtrip outputs remain under
Spark1 `target/media-fixtures/`; no distro tools/services were changed.

The fixture is consumed by `Fixture::start_audio`, the real guest's HTTPS media
request, and `test_audio_fixture.py`. That test checks its exact source hash,
STREAMINFO shape/decoded-PCM MD5, authenticated TLS payload and byte ranges.
Captured playback and generated regression output remain in ignored target/.
