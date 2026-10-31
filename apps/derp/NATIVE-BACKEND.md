# Native Derp backend port: staged core

`native_backend::Library<F>` ports physical listing, metadata resolution,
media offset reads and text read/save from the copied server onto the native
`Filesystem` interface. It exchanges typed Rust values directly in one address
space. There is no host filesystem call, Linux guest, process server or native
byte protocol in this core. It is not yet connected to the real frontend's
resource requests, so `selectInOs()` must continue to report unavailable.

The copied app's existing **16 MiB text document policy** is preserved for text
read/save. This is not an OS file or media limit: the executable regression
reads media beyond that offset. Text rejects NUL/binary and invalid UTF-8;
SHA256 expected-content hashes reject stale saves. Filesystem replacement is
an optional `AtomicReplace` typed extension: RAM storage stages the owned new
bytes and swaps only after validation, returning rejected ownership on failure.
It never implements replacement as destructive truncate/write. Failed writes
preserve bytes and the app mutation revision. This volatile RAM implementation
makes no crash-durability promise.

ARM verification on Spark3 in
`/home/crab/Projects/AluminOS-apps-20261031-c2806582`:

- Four native core tests cover real RAM listing/resolution/media, canonical
  path rejection, read-only/binary text, saved hashes/conflicts, rejected owned
  replacement and text-limit/storage failures without false mutation events.
- The actual copied server matches nine operations on the same fixture:
  physical listing, resolve, text read/save, expected-hash409, preserved bytes,
  binary400 and media206. Three mutated native receipts are rejected by fresh
  actual server instances; all owned processes exit0.
- Native filesystem package tests and architecture policy pass.

Reproduce remotely:

```sh
cargo +nightly-2026-10-26 test --manifest-path apps/derp/Cargo.toml \
  --target-dir target/derp-tests -j8
cargo +nightly-2026-10-26 run --manifest-path apps/derp/Cargo.toml \
  --target-dir target/derp-tests -j8 --example native_backend_contract \
  > artifacts/derp/NEW-native.json
python3 -B apps/derp/tests/native_backend_contract.py artifacts/derp/NEW-server \
  --backend artifacts/derp/reference/target/release/derp-media-server \
  --frontend artifacts/derp/reference/dist/client \
  --native artifacts/derp/NEW-native.json
```

Use `native_backend_controls.py` with the same inputs and a fresh output for
negative controls. The copied backend is the existing ARM binary, authenticated
by hash alongside its copied server-source, lock, assets and fixture inputs;
no build of the read-only original project occurs. Raw receipts, HTTP responses,
source hashes, backend output and cleanup remain in ignored
`artifacts/derp/native-{core-receipt*,server-contract*,server-controls*}`.
The first contract01 response-wrapper mismatch and the temporary test-only JSON
dependency policy rejection remain preserved. Current passing artifacts are
`native-backend-green02.log`, `native-filesystem-green03.log`,
`native-backend-architecture04.log`, `native-server-contract03/` and
`native-server-controls01/`.

Remaining port work: installing/verifying native frontend routing with cancellation/
completion ownership; real settings/virtual collections/file jobs and storage
integration; connection activation; then rendered in-OS workflows including
close/reopen and external/in-OS choice. The finite core contract is not a waiver
of those requirements, full application parity or guest acceptance.

`local::Ledger` stages local web-response ownership for that route. Admission
reserves a request before a native mutation; failed response/task admission
returns owned bytes. A generation remains live through callback acknowledgement,
including cancellation during a body callback and a closing event stream.
Five ARM regressions pass in `artifacts/derp/native-local-green01.log`, with
architecture checks in `native-local-policy01.log`; the pre-implementation
failure remains in `native-local-red01.log`. Run the app package command above
with `--test local`. This component alone installs no route or native server.

Follow-up `native-local-green02.log` covers seven tests, adding cancelled
uncommitted reservation → rejected commit → explicit abort and invalid-status
owned-reply return. `id-reservation-red01.log`/`id-reservation-green01.log` show
actual allocator rejection at global browser request admission: failure leaves
the identity retryable, and successful admission reserves the subsequent mapping
insert without allocation. The full browser-service package and policy pass.

The staged `personality/derp-desktop/web.rs` now translates the copied app's
physical listing/resolve, text read/edit, media byte ranges and initial event
stream into those typed operations. Its finite JSON string/scalar-object parser
and response writer allocate fallibly; it is not a general JSON implementation.
Unsupported routes return 501, and unsupported edit variants return 400 without
mutation. A successful save reserves its full response before replacing bytes.
Listing also exposed two fatal allocation paths: RAM directory snapshot names/
entries now reserve fallibly, and suffix classification no longer allocates a
lowercase path. Creation/map allocation policy remains unchanged.

Eight ARM web tests pass (`native-web-green06.log`), including rejection at
every allocation in listing and save, preserved files/revisions and successful
retry, Unicode/paired-surrogate/control escapes, malformed input and media
206/416 bytes. The actual normal copied frontend's `directoryFilesSchema`
rejects the original missing-extension response (`native-web-frontend-red03.log`)
and accepts the corrected response plus six missing-field negative controls
(`native-web-frontend-green02.log`). The real copied server matches 19 operations
including five Unicode save/read/hash pairs (`native-web-server03/`, owned exit0).
The receipt is `native-web-receipt05.json`. Earlier syntax/import failures and
both fatal listing allocation runs remain retained. App, filesystem, complete
personality tests, source policy and bare ARM kernel link pass in corresponding
`native-web-{app01,filesystem02,personality01,policy03,kernel01}.log`.

Reproduce the web tests using the personality manifest with `--test web`.
Run its `--example web_contract` into a new receipt and use the server comparison
command above with that receipt. Validate actual frontend decoding with:

```sh
artifacts/bun/bun-linux-aarch64/bun apps/derp/tests/native_web_frontend.ts \
  artifacts/derp/reference artifacts/derp/NEW-web.json
```

This wire translator alone installs no guest route, serves no frontend assets
and publishes no mutation SSE messages. Native service activation and rendered
in-OS workflows remain required. Its standalone finite-response media helper
buffers the selected range for the contract receipt; the local route now uses
the owned reader/chunk path described below. Guest media qualification remains
separate from these component receipts.

`bundle.py freeze ROOT MANIFEST` records the exact regular frontend file set;
`bundle.py emit ROOT MANIFEST SHA256 OUT` verifies that explicit pin and copies
authenticated bytes into owned generated inputs before emitting a Rust table.
The optional kernel build variables `ALUMINOS_DERP_ASSETS`,
`ALUMINOS_DERP_ASSET_MANIFEST`, `ALUMINOS_DERP_ASSET_SHA256` must be supplied
together. No bundle leaves an empty generated table. This preparation does not
install a route or change connection availability.

Five ARM bundle controls pass in `native-bundle-controls01.log`, including
wrong hashes, missing/extra files, symlink files/directories/manifest and altered
generated copies. The actual 66-file normal frontend (4,901,057 bytes) is pinned
by `artifacts/derp/native-bundle01/manifest.json`, SHA256
`eac8af5bfb39e042481c5054578ded359b69c769965cbdaed38c5bed30ed5f42`.
Its owned Rust table compiles on ARM; the opt-in bare ARM kernel preparation/link
passes in `native-bundle-kernel01.log`. Assets/tables remain ignored artifacts or
Cargo OUT_DIR. Execute the controls remotely with
`python3 -B apps/derp/tests/native_bundle.py`.

The staged native route now joins the global browser request ID map. Its local
capture uses the existing BrowserOwner FIFO, fallible owned allocation and
`try_enqueue`; rejection returns the exact lease for retry. Headers/body/finish
callbacks run after native borrows/masks end. A closing generation waits through
capture destruction, including nested cancellation. Only the explicit selected
InOs generation and reserved logical origin can dispatch locally; choosing the
same origin as External still uses the network. No route is installed by this
component yet, so production native availability remains false.

ARM checks in the same remote tree: six route tests (`native-route-green02.log`),
three tests importing the actual kernel capture code, and two tests extracting
the exact production common `State::start` (`native-local-boundaries02.log`).
The latter injects an actual admission allocation failure before both native and
remote side effects and proves same-ID retry, common duplicate-ID rejection,
stale generation rejection and no native-unavailable fallback. Capture tests
cover nested body cancellation, callback mask/borrow exclusion, retained bytes,
executor rejection and both capture allocation failures. Complete personality
tests/policy and bare ARM kernel link pass in `native-local-personality01.log`,
`native-local-policy03.log`, `native-local-kernel01.log`; later additive capability
checks are recorded in CONNECTION.md. Transport/owner shims test composition and
ownership here; they are not live guest or rendering evidence.

Reproduce remotely with `--manifest-path tests/browser-services/Cargo.toml
--features test-browser-shell` for the boundary suite, and personality manifest
`--test web_route` for the route suite. Native service installation, complete app
configuration/settings and streamed media remain active work.

Native configuration preparation now derives editable folders from the actual
Library write policy and identifies one non-namespaced AluminOS Library, without
host paths or a trash capability. The actual copied `serverConfigSchema` accepts
it alongside `directoryFilesSchema` (`native-config-frontend01.log`, receipt
`native-config-receipt01.json`). Eleven ARM web tests pass in
`native-config-green01.log`; the old route's 501 failure is retained in
`native-config-red01.log`. Configuration/settings persistence and guest route
installation are separate; this endpoint alone enables neither native choice
nor unsupported file operations.

Native media preparation adds typed `ReadSnapshot`/`FileReader` to the filesystem
service. RAM readers retain the same immutable file allocation across atomic
replacement, write, truncate, removal and filesystem destruction. Opening a
reader neither allocates nor copies file bytes. Shared writers copy privately
using fallible allocation; atomic replacement reserves its small Arc record
before consuming caller bytes, returning the exact Vec on rejection. The pinned
nightly's `allocator_api` supplies `Arc::try_new`; the service still forbids
unsafe code. Map/file creation retains its existing allocation policy.

`RamFilesystem::empty` adds an allocation-free virtual root for service startup;
the existing constructor remains available. Root directory/path errors and
subsequent create/list/remove behavior match the original. No-op/invalid writes
avoid copy-on-write allocation. Fifteen filesystem tests pass in
`native-snapshot-green04.log`, including six snapshot/allocator tests and a
root-invariant comparison. Red API, no-op-allocation and missing-empty-root runs
remain in `native-{snapshot-red01,snapshot-noop-red01,empty-root-red01}.log`.
Affected app/web tests pass in `native-snapshot-{app01,web01}.log`; policy passes
in `native-snapshot-policy01.log`. This supplies owned readers for offset streaming.
The current bare ARM kernel/native C++ link passes in
`native-snapshot-kernel02.log`.

The local route now consumes a typed immutable reader and publishes at most one
64 KiB owned chunk per request before its real callback/destructor acknowledgement.
That is an I/O scheduling batch, not a file-size or OS resource cap. Header/task
rejection blocks further reads; atomic save during a read preserves the opened
version. Cancel/stop keeps the reader through terminal acknowledgement. Storage
and chunk allocation failures publish a native failure (callback error8), while
cancellation remains error6 and success error0. They do not claim a network/TLS
failure or alter the selected server's connection state.

Raw ARM checks: `native-media-chunk-red01.log` catches the old whole-range copy;
`native-chunk-ledger-green01.log` passes nine ownership tests. Eleven route tests
pass in `native-media-chunk-green04.log`, including large ranges, live replacement,
backpressure/read counts, lease drops, cancel/new generation, read failure and
empty/416/malformed requests. The green03 test-helper type error is retained.
Actual kernel capture error8 is exercised in `native-media-delivery01.log` and
the complete shared boundary suite in `native-media-boundaries01.log`; full
personality/policy/kernel link pass in `native-media-chunk-green02.log`,
`native-media-policy01.log`, `native-media-kernel01.log`. The real copied server
matches 19 operations again (`native-media-server01/`, owned exit0), now with
range bytes collected from the actual local route/ledger in
`native-media-receipt01.json`. Native installation and rendered/media decoder
workflows remain outstanding; these are component and copied-server contracts.
