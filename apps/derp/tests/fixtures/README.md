# Native text oracle fixture

`arm-notes-glyphs.rgb.zlib` contains the fixed 236×16 RGB document-text region
at `(60,176)..(296,192)` from the independently inspected cold10 text capture.
The full capture SHA256 is recorded in `native_oracle.py`; the decompressed
region hash must match `TEXT_REGION_SHA256`. It contains only the deterministic
fixture text “Derp ARM acceptance document”, without chrome or run metadata.

`native_oracle_test.py` consumes this small positive fixture and rejects a
changed pixel. Full captures remain ignored review artifacts. This unit fixture
checks the glyph matcher; actual text readiness still requires the current
guest's native identity, host requests and retained/scanout proof.

Parent ARM replay checks the authenticated full positive capture against the
actual Loading-editor15 negative. The positive fixture also fails an always-false
matcher mutation; all five native-oracle controls pass after restoration. Raw
replay and mutation logs stay under ignored
target/parallel-arm-integration/derp-native-text-review/.
