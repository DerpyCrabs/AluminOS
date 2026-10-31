# Rendered completed-player references

These deterministic fixtures are consumed by `ended_player.py` and
`test_mode_oracle.py`. They contain tiny RGB8 glyph/icon/thumb regions, not
full screenshots or benchmark logs. Full original captures remain in the
allocated Spark1 tree under the source paths in ended-player.json.

- ended-player.rgb8:2892 bytes. Four regions encode the actual elapsed0:04,
  duration0:04, play triangle and completed seek thumb. They are byte-identical
  in the independently inspected720x484 and608x412 native content captures.
- ended-player-controls.rgb8:2100 bytes. Actual paused elapsed glyphs, partial
  seek endpoint and playing Pause icon are substituted separately in unit
  controls; none can satisfy the completed-player reference.
- ended-player.json records exact per-layout measured content-relative regions,
  source capture/hash, per-region offsets/hashes, whole-file hashes and original
  frontend/CSS provenance. The two exact extents are deliberately bounded.

The original AudioViewerPane chooses an expanded layout with a272px playlist
at width>=640/height>=236;608x412 uses its standard layout. Both use112px artwork,
16px padding/gap and36px transport controls. Their separately measured reference
placements are selected using actual public Page viewport and native content
bounds. There is no scaling/resampling or backing-allocation inference.

Reference Ended PPM SHA256:

- expanded:81a59931a8bf4ed3a35c10a76ad9f4c75eda0b3c934d6889d9f1bafa326c5866
- standard:49f76b138e98040af1b3f1a353a9a2311fa8b07b1277dad14090476723e91935

These references alone grant no guest acceptance. The media gate additionally
requires latest nonempty64+ body and overlay proofs, matching QMP pixels, actual
Page viewport/content agreement, complete PCM, the independent WAV and ordered
quit. Old wide-reference source lacks the new public viewport marker; tests use
an explicit model observation and do not invent historical guest proof.
