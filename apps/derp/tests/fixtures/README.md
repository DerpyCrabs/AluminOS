# Native text oracle fixture

`unmodified-worker-startup.js` contains the exact shared-worker client, playback
subscription and application-startup excerpts from the unmodified server asset
`/assets/index-DD3JqQWI.js` (SHA256
`84c8d8d98bd2f9aeeb26fc5c2c966b93472120360dd79da4fecea8235f5eedb8`).
`node --test apps/derp/tests/worker-capability.test.mjs` consumes this small
fixture: the exposed rejecting constructor aborts before mounting; capability
absence selects the client's existing SSE fallback and reaches mounting. The
test supplies lifetime and mount hooks, while retaining the real startup
generator's ordering and subscription cleanup. Full asset captures and logs
remain under ignored `target/spark3-click-owner-regression/actual3001/`.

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

`key-diagnostic.ts` records scalar data inside the existing copied app Window
listener and snapshots only on explicit diagnostic close. The ARM fixture and
actual patched-listener tests consume it, including no-event/overflow/disposal
cases. The diagnostic builder replaces real close flush; this is not real
failed-save veto. Current app focus repair is separately reviewable.

`source-folder-{icon,modal}.rgb.zlib` are the25×21 RGB region `(64,208)..(89,229)`
from retained run59 Source row and its operations-modal negative. Full raster
SHA256s are b2e7e15b07956d8a7f547cda5e7c8be895eacba519b0cc72eb90005ff2c18e81
and e189612dfbfe0887c3ba4ce7abfa8c40093b69e5ae5486de9687854ecfed4d2b.
`native_oracle_test.py` consumes both; always-true/false mutations fail. This
827-byte fixture pair verifies a known blue folder icon in the finite720px list
case, not general file names, responsive cards or media content. The fresh host
job/files and full independent guest frame remain separate acceptance evidence.

`library-row-icons.rgb.zlib` (1165bytes) and `library-loading-icons.rgb.zlib`
(47bytes) are deterministic RGB crops consumed by `LibraryRows` in
`native_oracle_test.py`. Both decode to25×314 RGB8 at x64,y236 in1024×768 output,
below the virtual Favorites/Most Played rows. The positive is actual x86launch03
QMP014, full SHA256
6a0a8d8baa57ed94fe683cc641dcdaad3078f246263dc7ae5f66e28fb455d93e;
its decoded crop SHA is0728ce4cef3d6be9740f0cc40ad415fc7ef58af133d8e22a67f489076089c1aa.
The negative is actual x86launch02 QMP013, full SHA256
3eebd00864cebc760f825861445061b09d01c1cf10e9617b9864c6a361896faa;
its decoded crop SHA is12fbc6d2e411d08665b880cfbb3c60cdf466dd1ae28bc31c5a7e45892918fae0.
These finite-list icon markers are combined with an actual successful root-files
response and independent per-view body/overlay proofs. Virtual rows alone reject;
no further window, transfer or media workflow is proved by these crops.
