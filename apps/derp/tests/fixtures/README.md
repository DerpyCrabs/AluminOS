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

`primary-feed-probe.js` is finite test content for the unchanged primary browser
while four native app windows stay live. The replay harness authenticates its
exact bytes in served HTML; the Bun regression executes both capability branches
and rejects bad status/wrong file metadata. It has no timer and adds no element
to native app documents. Provisioned HTML still differs byte-for-byte for every
view; production JS/CSS remain unchanged. The primary control turns green only
after an actual ordinary HTTP response identifies CopyTarget/keep.txt as a
12-byte text file. It is not shell navigation or normal editor acceptance.


`scheduler-snapshot.js` is diagnostic-only finite scalar trace inspection. Its
function is consumed by the pinned copied-source builder and the Bun regression;
defining it installs no callback. The builder replaces the existing close-flush
callback, so its synchronous throw tests diagnostic veto only. Overflow, a full
trace or incomplete pending-ID set cannot prove scheduler inactivity. It changes
neither the production frontend nor the engine's scheduling implementation.
