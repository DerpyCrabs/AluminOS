# Native Derp backend: current implementation

The optional native route serves authenticated copied frontend assets and calls
`native_backend::Library<F>` directly in the same image, address space and
privilege level. It uses native storage; no host server, Linux guest, compositor
process or portal implements these calls. The reserved logical origin selects
local dispatch only for the explicitly selected InOs generation. Selecting that
same origin as External still uses the network. Local dispatch makes no TLS or
network transport claim.

Default builds install no native frontend and report `inOsAvailable: false`.
With an explicit authenticated bundle, composition installs the real frontend,
native Library and request route before publishing availability. The native
store starts as an empty, volatile root unless separate authenticated initial
Library files are explicitly supplied. Availability is not Connected:
connection state advances only after the genuine feed/dispatch path completes.
Native installation and owner-composition tests are described in CONNECTION.md.

Supported native operations are physical listing/metadata, text read/atomic save,
atomic text creation/save-as, creation of folders with an existing parent, file
and empty-folder removal, media ranges, initial feed and mutation resync,
configuration derived from
the Library write policy, and volatile view/sort/column/autosave/transition
preferences, atomic tree rename/copy and copy/move file jobs with conflict choices.
Other preference operations, virtual collections and further native app workflows
remain required work. The bounded native Library/
text replacement/save/cold-reopen/PNG workflow is now physically qualified;
see NATIVE-HOST-GATE.md for exact scope, pins and retained failures.
Unsupported operations fail explicitly; there is no external-server fallback.
Creation is explicitly enabled only for a backend with `AtomicCreate`; old
RAM/BTree routes do not advertise it. All success-response allocation precedes
namespace mutation. Recursive deletion, implicit parent creation,
base64 creation and upload remain unsupported; nonempty-directory removal
returns 501 without deleting anything. Missing parents fail instead of creating
a partial path. The copied server comparison covers the supported subset.
This is not complete copied-backend parity, audio or long-run stability acceptance.

## Storage and completion ownership

The original copied app's **16 MiB text document policy** is preserved. It is not
an OS file/media limit: tests read media beyond that offset. Text rejects binary
NUL/invalid UTF-8 and uses expected SHA256 hashes to reject conflicting saves.
`AtomicReplace` returns the exact rejected Vec and preserves existing bytes and
revision on failure. A successful save reserves its wire response before the
native mutation. Volatile storage makes no crash-durability promise.

`ReadSnapshot`/`FileReader` retain an immutable version across replacement,
write, truncate, removal and filesystem destruction. Opening a RAM reader
neither allocates nor copies file bytes. Shared writers stage a fallible private
copy; replacement allocates its Arc record before consuming caller bytes. The
pinned nightly uses `allocator_ext` for `Arc::try_new`; filesystem code still
forbids unsafe. RAM map/file creation retains its existing allocation policy.
`RamFilesystem::empty` provides an allocation-free root with the original path,
root-directory and subsequent-operation invariants.

Remote/local requests share the existing global browser ID admission. Mapping
storage and local terminal lifetime are reserved before side effects. Owned
captures use the existing BrowserOwner FIFO; callbacks run outside native State
borrows and allocator masks. Rejected executor adoption returns the exact lease
for retry. A generation remains live through capture destruction, including
nested cancellation and a queued terminal callback. Windows remain in the one
existing desktop Registry.

The local media route retains an opened reader and publishes at most one 64 KiB
owned chunk per request before callback/destructor acknowledgement. This is an
I/O scheduling batch, not a file or resource quota. Header/task rejection blocks
further reads; a concurrent save preserves the opened version. Stop/cancel holds
the reader through terminal acknowledgement. Native read/allocation failures
finish with error8, cancellation with error6, and success with error0; these do
not claim a network/TLS failure or change selected-server connectivity.
The standalone buffered wire helper remains only for finite contract callers.
JSON/query/SSE translation stays in the app/web personality; native storage and
app services exchange typed values.

Preferences are a native typed service, with complete private drafts and stale
draft rejection. Wire serialization, including the success reply, must finish
before commit. Allocation rejection preserves current preferences and request
ownership. Changes issue real native resync events and survive client-generation
changes; they do not claim disk persistence. Unsupported preference operations
return 501. Original copied defaults and supported mutation responses match the
real server, including omission of an unspecified autosave readOnly field.

The installed native composition now uses `resource::ResourceVolume`. Initial
files borrow authenticated static bytes; file creation and private overlays
reserve metadata/payload ownership fallibly before publication. Older readers
retain static or owned versions. RAM/BTree allocation behavior is unchanged.

## Authenticated frontend inputs

`bundle.py freeze ROOT MANIFEST` records the exact regular frontend file set.
`bundle.py emit ROOT MANIFEST SHA256 OUT` authenticates the explicit pin, copies
owned bytes and emits a Rust table. Kernel inputs
`ALUMINOS_DERP_ASSETS`, `ALUMINOS_DERP_ASSET_MANIFEST`,
`ALUMINOS_DERP_ASSET_SHA256` must be supplied together. Generated assets/tables
stay under ignored artifacts or Cargo OUT_DIR.

The actual 66-file copied frontend is 4,901,057 bytes. On Spark3 its descriptor is
`artifacts/derp/native-bundle01/manifest.json`, SHA256
`eac8af5bfb39e042481c5054578ded359b69c769965cbdaed38c5bed30ed5f42`.
Optional initial Library data is separate: use `bundle.py freeze --library ROOT
MANIFEST` and supply `ALUMINOS_DERP_LIBRARY`, `ALUMINOS_DERP_LIBRARY_MANIFEST`,
`ALUMINOS_DERP_LIBRARY_SHA256` together. This requires the explicit frontend
composition. Regular-file, exact-set, hash, duplicate-key and path controls apply;
there is no `index.html` requirement for Library files. Generated `FILES` and
frontend `ASSETS` remain separate. Installation builds a private resource volume,
Library and route before publishing availability; rejected capacity/paths leave
no partially installed service. No Library input preserves an empty root.

The Spark3 owned three-file input is `artifacts/derp/native-library01/manifest.json`,
SHA256 `b9d7d754df0ca3872b4540a36aae6c36d2018f07c61c8b3a17c228f19aecc7d1`
(768,739 bytes). It copies the prior owned live fixture's PNG, WAV and text
payloads; it does not modify the fixture or original reference.

The real normal frontend schema and package lock are authenticated in the
frontend-check receipts. The read-only original project is never modified.

## Verification and reproduction

All checks execute on assigned Spark3 in
`/home/crab/Projects/AluminOS-apps-20261031-c2806582`. Raw output below is relative
to its ignored `artifacts/derp/` directory; failed runs are retained.

| Check | Latest retained evidence |
| --- | --- |
| Native core/real RAM contracts and original copied server | `native-server-contract03/`, `native-server-controls01/` |
| Actual frontend schemas, Unicode/scalar JSON and every listing/save/resolve allocation failure | `native-config-green01.log`, `native-config-frontend01.log` |
| Fifteen filesystem tests, immutable readers, rejected owned replacement and no-op/root invariants | `native-snapshot-green04.log`, `native-snapshot-policy01.log` |
| Nine ledger lifetime/chunk tests | `native-chunk-ledger-green01.log` |
| Eleven route tests: ranges, replacement, real read counts/lease drops, backpressure, cancel, empty/416/malformed | `native-media-chunk-green04.log` |
| Actual kernel capture and extracted production common admission | `native-media-delivery01.log`, `native-media-boundaries01.log` |
| Real copied server: 19 operations including Unicode save/read/hash and actual local-route range bytes | `native-media-server01/`, `native-media-receipt01.json` (owned server exit0) |
| Bundle guards and opt-in ARM preparation/link | `native-bundle-controls01.log`, `native-install-kernel01.log` |
| Source policy and ARM kernel/native C++ link | `native-media-policy01.log`, `native-media-kernel01.log` |
| Native preferences, rollback at every allocation, stale drafts and generation/resync | `native-settings-green02.log`, `native-settings-core01.log` |
| Production population composition: all allocation failures, invalid paths, static reader and saved versions | `native-population-owner-green04.log` |
| Twelve frontend/Library bundle and actual build-function controls; populated opt-in ARM link | `native-population-bundle-green02.log`, `native-population-kernel01.log`, `native-population-policy01.log` |
| Actual ARM native Library/feed/Connected/text replacement/save/full-retire/cold-reopen/PNG | `native-host05/qualification01.json`, `native-host05/parent-replay01.json` |
| Native create/save/remove ownership, all allocation failures and read-only/uninstalled guards | `native-file-personality01.log` (17 route tests), `native-file-policy01.log` |
| Actual copied frontend path policy accepts the returned native root/file/nested permissions and rejects a read-only policy | `native-config-client-policy01.log` |
| Current app suite, copied frontend schemas and populated ARM kernel/C++ link | `native-file-app01.log`, `native-file-frontend01.log`, `native-file-kernel01.log` |
| Resource-backed receipt compared with 36 real copied-server operations | `native-file-receipt01.json`, `native-file-server02/` (owned server exit0) |
| Actual copied preference schema and 27 real server operations | `native-settings-frontend02.log`, `native-settings-server02/`, `native-settings-receipt02.json` |

Earlier parser/schema setup errors, fatal directory-allocation negatives,
whole-range-copy regression, pending-online failures and DNS-resolution failure
remain in the corresponding `*-red*`/earlier `*-green*` outputs. Logs and captures
support these executable tests; they do not replace guest interaction gates.
`native-settings-server01/` also retains the real-server mismatch that exposed
the required transition-response field; server02 passes after that correction.
Population owner green01/02/03 retain test-oracle count, static-lifetime and
independent string-literal pointer assumptions corrected in green04. These are
component checks, not physical Library/editor/media acceptance.
`native-file-server01/` retains an owned fixture configuration failure: an empty
editable-folder string did not permit writes in the copied server. Server02
uses explicit `notes.txt`, `Created` and `empty.txt` fixture paths and passes.

```sh
cargo +nightly-2026-10-26 test --offline --manifest-path apps/derp/Cargo.toml \
  --target-dir target/derp-tests -j8
cargo +nightly-2026-10-26 test --offline \
  --manifest-path personality/derp-desktop/Cargo.toml --tests \
  --target-dir target/derp-tests -j8
cargo +nightly-2026-10-26 test --offline \
  --manifest-path tests/browser-services/Cargo.toml --features test-browser-shell \
  --target-dir target/derp-tests -j8
python3 -B apps/derp/tests/native_bundle.py
```

The standalone resolved lock is retained as `native-install-green02-Cargo.lock`;
restore it to the personality manifest directory and add `--locked` for that
exact resolution. Run its `--example web_contract` into a fresh receipt, then
`native_backend_contract.py` with fresh output, copied backend/frontend and that
receipt. `native_web_frontend.ts` uses pinned Bun and imports the actual copied
frontend schemas. Result receipts record hashes and explicitly report
`guest_hosting: false` and `full_backend_parity: false`.

The existing non-SMP shell diagnostic policy now emits `derp-local admission`
with C++ request ID, selected generation, method, path and owned local key after
successful common admission. It uses stack `format_args` and the existing direct
console sink, with no callback or heap formatting. This permits matching actual
local read/save/media requests to existing browser response IDs. Spark3 actual
production `State::start` extraction passes three controls in
`native-local-trace-green01.log`; a fixed formatting sink keeps an armed allocator
rejection untouched. `native-local-trace-red01.log` preserves standalone lock
refresh rejection; red02 shows the missing trace. Policy01 also passes. These
receipts supplement physical data/retirement/reopen gates and do not replace them.

The additive `Library::transfer_entry` capability wraps `AtomicTransfer` with
Library-relative path/root admission, editable policy and checked revision.
Only successful namespace publication advances the revision. Spark3 passed two
new typed tests, including every real allocation failure with unchanged source,
no destination, stable revision and retained reader, plus four existing core
tests. Logs: `artifacts/derp/native-transfer-library-{red01,green01}.log`.
At that checkpoint rename/copy routes and file-job semantics were not installed;
the later checkpoints below now supply those components.

Native rename/copy now opt in through the installed ResourceVolume route. Exact
copied request/reply contracts support files and complete directory trees; the
simple endpoints reject existing destinations. Per-stream path-moved/files-changed
bytes and the full success reply are prepared before mutation. Backpressure keeps
bytes and FIFO order; generic resync waits until actual mutation-body ACK, including
returned deliveries. Generation stop and terminal ACK clear only the matching
stream records. This does not qualify rename/copy in a rendered guest.

Spark3 route22 and actual production owner-composition tests pass, with red missing
capability and red post-enqueue/resync allocation regressions retained. The full
personality suite passed37 tests before the final narrow same-path missing-source
mapping correction; affected route22/owner1 then passed again. The actual copied
server matched48 operations (12 new rename/copy/byte-retention operations), owned
backend exited0. The unmodified copied frontend path handler accepted two native
moves and four negatives; handler SHA43ff0b14e8e26e044a45a3ab8ba08ace74d0023f6bd29781ba6bf6e91c7349fc.
Final native receipt02 is byte-identical to receipt01, SHA
2f3092faf8249ef3b771c2fc8c18537c0343dc78896278751a39bf139e72c026.

Raw results in owned `artifacts/derp/`: `native-transfer-route-{red01,green01,green02}.log`,
`native-transfer-event-ack-red01.log`, `native-transfer-install-red01.log`,
`native-transfer-personality-green{01,02}.log`, `native-transfer-real-server01/`,
`native-transfer-real-frontend01.log`, `native-transfer-web-receipt0{1,2}.{json,log}`
and `native-transfer-policy0{1,2}.log`. Policy01 identified missing new-file budgets;
policy02 passes after exact test-only forwarding/zero-production budgets. No new
VM or original-server mutation was performed. Reproduce component checks with
`cargo +nightly-2026-10-26 test --manifest-path personality/derp-desktop/Cargo.toml
--offline --locked --test web_route --test owner_adapter --target-dir target/derp-tests`
on the allocated ARM checkout. Real-server comparison uses
`apps/derp/tests/native_backend_contract.py` with the owned pinned binary/dist and
native receipt; real-client replay uses `native_transfer_frontend.ts` with Bun1.4.4.

The safe `file_jobs` service underlies the installed copy/move wire routes below.
It owns generation/scalar IDs, queued/conflict/terminal progress, copy/move choices,
pre-reserved errors and a prepared admission that consumes no ID until commit.
Prepared per-item steps own source/destination names and pin the Library revision;
save, recreation or namespace changes reject stale execution without committing
bytes/progress. Repreparation observes the new source version. Successful copies
and moves count logical source-tree bytes, including immutable-lease copies;
skips/failures add zero. Physical payload sharing is separate internal evidence.

Spark3 passed native-transfer9 plus existing core4 with pinned nightly: logical
counter/revision checks, all conflict choices, cancel-before-execute, old-generation
rejection, source-disappeared failure, and real allocation rejection at every
admission/step/execution allocation. Source disappearance now records a terminal
failure rather than leaving polling active. Logs retained as
`artifacts/derp/native-file-jobs-{red01,green01,green02,green03,green04,policy01}.log`
and `native-file-jobs-source-missing-red01.{rs,log}`. Green03 reused Cargo's stale
negative artifact after rsync restored an older source mtime; explicit source
timestamp refresh rebuilt the authenticated current content for green04. Its
source pins are `native-file-jobs-green04-sources.sha256`. Future destructive
negative variants use separate build caches. Wire schema/handler/counter replay is recorded below. A reviewed later guest
remains required for physical clipboard/rename/move/copy acceptance.


## Copy/move job wire and copied client contract

The installed native transfer capability now serves POST/GET `/api/file-jobs`,
GET status, POST cancel/conflict. IDs are opaque `local-{generation}-{serial}`;
old IDs cannot address new generations. Fallible JSON string arrays preserve
Unicode/escapes and reject other shapes. Replies, error storage and per-stream
mutation event bytes precede namespace mutation. Poll advances one prepared
revision-pinned item; capacity failure records an accurate failed item with no
false byte commit. Stop cancels uncommitted old-generation work. Trash, delete
jobs and archives still return501. Existing simple empty-folder deletion remains.

Spark3 passes44 personality tests (route28, real included production owner1,
JSON1 and existing boundaries/wire checks). The owner fixture exercises actual
installed move jobs, logical17-byte completion and the retained payload pointer.
New controls include admission/poll allocation sweeps, cancelled/stopped queued
jobs, two-stream path mutation ownership, unknown/stale IDs and unsupported input.
A shared-Runtime boundary-fixture race was exposed and fixed separately with a
fixture mutex; no runtime/ABI change. All failures remain in ignored artifacts.

Actual Route receipt SHA418b69b7cb572597978f02f70bbce5b5395b4da1d62a2890d146e0e13df3674d
passes the pinned copied schema, clipboard and close handlers with Bun1.4.4:
copy16, move8 logical bytes, failed-source0; exact max-u64 clipboard generation,
held completion/close flush, failure preserving cut and five corruption negatives.
A fresh owned copied server passes8 operations and verifies actual bytes. Copy
counter16 matches; its fast move reports0 payload bytes while the approved native
counter reports8 committed logical bytes. This distinction is explicit, not an
exact move-counter parity claim. Old rename/copy receipt remains byte-identical.

Raw: `artifacts/derp/native-job-{wire-*,json-*,personality-*,policy01.log}`,
`native-job-real-{frontend01.log,frontend02.log,frontend03.log,server01/}`, and
`native-job-wire-receipt01.{json,log}`. Frontend01's helper compared JSON property
order and then awaited a GET after its own rejection; it was diagnosed/terminated.
Frontend02 fixes comparison/waits; frontend03 also pins all three copied contract
source hashes, with a20-second outer bound.
Reproduce via the `file_jobs_contract` Rust example, `native_jobs_frontend.ts` and
`native_jobs_contract.py` on the allocated owned ARM tree. No new guest ran.
Native retained open/closed targets and path-keyed preferences after rename remain
an explicit lifecycle followup; rendered new file-operation acceptance is open.

Prepared preference path transactions are staged as a separate typed component.
They map supported view/sort/autosave keys using copied normalized component
boundaries, preserve readOnly, handle destination collisions/replacement and
remove subtree keys. `commit_with` rejects a stale draft before invoking native
storage, returns the complete draft on storage failure, and publishes it without
allocation only after storage succeeds. No post-storage rejection is possible.
This is not wired to route mutations yet. Spark3 passes preference3/transfer11,
including every metadata allocation and real FS allocation failure followed by
retry using the exact returned draft, plus source policy. Raw
`artifacts/derp/native-path-preferences-{red01,green01,green02,green03,green04,policy01}.log`
retains the initial missing-API red and two map-order test failures; final output
matches copied map key ordering and assertions address policies by path.

Supported route mutations now prepare and atomically publish path preferences:
rename/move retarget keys, replacement copy clears destination keys, and supported
file/empty-folder deletion removes keys. Failed filesystem operations retain the
old preference snapshot. Deletion also owns path-removed stream bytes before the
operation. Native job failures do not commit their prepared preference drafts.
Spark3 route30/owner1/web11 and source policy pass; red missing moved readOnly
and the full real allocator rollback sweep are retained. The expanded real copied
server corpus matches57 operations including Unicode file/folder rename, moved
view/sort/autosave/readOnly settings, copy and deletion cleanup. The real copied
path handler accepts two moves and one removal. Raw:
`artifacts/derp/native-path-preferences-{route-*,personality-green01.log,web-receipt01.*,real-server01/,real-frontend01.log}`.
Receipt SHAac10593cc9ab64c5d068162def7f6f10b4060efa41c9a10fb983dcdd78e56e1e.
These source/component results do not qualify a frozen compiled frontend ABI or
native retained-target close/reopen after rename; those gates remain open.

Prepared retained-target transactions (pure component)

`Applications`/`Windows::prepare_path_change` own a fallible draft for a canonical
component-prefix move or removal. `commit_path_change_with` validates every
affected AppId, target and phase, holds the existing exclusive policy borrow
across an atomic native storage operation, then publishes without allocation.
Storage failure returns the complete draft. Loading/ready/closing/closed phases,
close tokens, reader flags and live window/view identities survive moves;
association follows the destination name, while directories remain directories.
Deleted/replaced destination targets retain active lifetime identity and their
original path, but cannot ready/reopen or reappear in closed history. Reusing a
path does not revive invalidated history. `closed_target` rejects invalidated
history; `namespace` exposes the existing service identity for admission.

Spark3 lifecycle21/transfer14 pass, including every draft allocation failure,
real filesystem allocation rollback and retry with the returned draft. Raw
`artifacts/derp/native-path-targets-{red01,green01,green02,green03}.log`.
Root/State routing and queued-open Library revision admission are not installed
by this pure component. No rendered rename/reopen or fresh clipboard guest claim.

Drafts also bind a private, checked monotonic policy token, independent of AppId
and namespace text. Recreated same-text policy instances cannot consume old
drafts even with identical recycled AppIds/targets/phases; moving the original
policy retains its token. Preparation binds it only after successful draft
allocation and now requires `&mut self`. There is no identity lookup or additional
registry. Spark3 cross-instance red fails before the fix; lifecycle22/transfer14
then pass, including allocator rejection/retry. Raw
`artifacts/derp/native-path-owner-{red01,green01}.log`.

Installed retained-target composition and queued launch freshness

The installed route now requires the existing Root Windows policy for start and
job advancement. Root admission checks selected InOs, exact generation and
namespace through direct fallible borrows while State is already borrowed;
it never reenters Owner State/Registry. Missing/busy policy rejects new work
before mutation, while existing responses/media/SSE still drain. Executor
retirement uses the nonmutating drain and cannot execute a queued file job.
Old-generation saves remain admitted during close flushing/veto until retirement.
Moves/removal/replacement prepare target and preference drafts, replies and
retained event bytes before atomic storage; publication is allocation-free.

Existing queued Open/Reopen jobs now carry generation and native Library revision.
Native enqueue resolves the exact target before owning a URL/capture; execution
rejects any changed revision before window/view/factory admission. This includes
same-generation rename/replace/save and conservatively unrelated writes. A retry
must prepare again; queued URLs/targets are never rewritten. External launches
retain their existing behavior. The State revision borrow ends before borrowing
Windows or Desktop/Registry. No additional registry or foreign callback was added.

Spark3 full personality suite passes (route34, owner1, web11 and boundary/feed
controls), common production admission/poll/retire6 and source policy pass.
Actual included Root plus extracted production State methods cover stale open
and reopen with zero factory/view admission, fresh reopen, busy/wrong identity,
allocator rejection and save-before-close-veto. Installed route tests cover cold
typed reopen/read, immutable old readers, allocation rollback and exact SSE Body
ACK retention during busy draining. ARM single-CPU shell-input and SMP shell
kernel checks, including native C++ compilation, pass using existing frozen
c752 inputs. This is a source/typecheck/component checkpoint, with no new image,
guest or clipboard/rename rendered qualification.

Raw Spark3 `artifacts/derp/native-retarget-{route-*,owner-*,common-*,combined-*,personality-green01.log,kernel-check01.log,kernel-smp-check01.log,policy01.log}`
retains initial missing-API red and fixture failures (missing alloc import,
incorrect request-ID reuse expectation and unrelated completion ordering).
`native-retarget-negatives01/` and `native-retarget-negatives02/` retain isolated current-source guard negatives
for launch revision, route enforcement, mutating retirement, busy poll fallback
and old-generation close-flush rejection, with unique root Cargo directories.
The first close-flush negative aborted in its test callback; the fixture now
records that error and asserts outside the callback. Both runs remain retained.
Reproduce host suites with `cargo test --manifest-path personality/derp-desktop/Cargo.toml
--target-dir target/derp-retarget -j6` and `cargo test --manifest-path
tests/browser-services/Cargo.toml --features test-browser-shell --test
request_admission --target-dir target/derp-retarget-common -j6` on allocated Spark3.

Clipboard output now copies directly from the validated native snapshot into
the caller-owned buffer while the synchronous Windows borrow is held. It shares
the existing target field/range checks, allocates no temporary path String, and
preserves generation/index errors and demand-query size reporting. Spark3 red
records the former query's one allocation; green boundary3 plus the added
null-with-capacity case, ARM shell-input check and source policy pass. An armed
rejecting allocator remains untouched for long UTF-8 paths, query/short/exact
buffers and stale snapshot/index rejection. Raw
`artifacts/derp/native-clipboard-output-{red01,green01,green02,kernel-check01,policy01}.log`.
This is a caller-buffer capacity fix, without changes to the compiled frontend
contract, legacy paste, frozen Memory05 or guest qualification.

Coordinator review found that the production Backend still collected a live
registry snapshot for those read-only Runtime calls. The included production
adapter regression counted five allocations across live/has-files/metadata/
demand/exact queries. A typed `with_windows_read` port now borrows immutable
policy/registry data directly; mutation detection remains on the existing
mutable port. The same production queries allocate nothing with an armed
rejecting allocator, preserve composition notifications and restore all borrows.
Spark3's `AluminOS-apps-preferences-parent-20261101/target/preferences-parent01/`
retains `clipboard-root-red02.log` and `clipboard-root-green01.log` (51 tests);
`clipboard-root-red01.log` retains the initial test compilation mistake.
This qualifies native query conversion and its real Backend path, not C++/JS
allocation or a rendered clipboard workflow.
