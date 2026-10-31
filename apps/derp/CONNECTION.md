# App connections: active implementation

The copied Axum/Tokio backend currently runs on the remote host, outside the OS.
The native in-OS backend remains a required port, not an accepted capability.
Server selection must keep the old generation until close vetoes and producer
retirement complete; feed, clipboard and late work cannot cross generations.

First lifecycle batch: native feed unsubscribe now retains its subscription and
local final-reference ownership on rejection, so callers can retry. Offline
intent before the first channel is applied before its queued producer starts.
The copied build accepts only the exact previous reviewed helper for upgrades.

Spark3 verification in `/home/crab/Projects/AluminOS-apps-20261031-c2806582`:
8 native-feed tests pass (37 assertions), and the normal copied frontend build
and its registered regression suites pass. Reproduce with `apps/derp/build.py`
and the dedicated copied app/Bun arguments from README. Raw logs are retained
under `artifacts/derp/connection-feed-{red01,red02,green01,green02}.log` and
`connection-build01.log`. red01 is a missing-helper setup error; red02 reproduces
the two behavioral failures; green01 preserves an over-eager online update
caught by the regression. These are actual copied helper/Effect contracts, not
rendered guest acceptance. Live disconnection/reconnection and generation
selection still require guest gates.

Followup allocation-error batch: applying pending online state after subscribing
can throw. The caller now releases the newly owned subscription on rejection;
if rollback also fails, it reports that cleanup failure and retains the exact
identity for a later update/release retry. No reference handle is silently lost.
`connection-feed-online-red01.log` reproduces both cases, and
`connection-feed-online-green01.log` records 10 ARM Bun tests/48 assertions.

## Selection API batch

`AluminOSDerp::install_connection_bindings(realm, global, view)` installs the
separate immutable `window.derpConnection` object in the shell realm. Only a
live Shell-role view in the shared Registry may control it. The synchronous
methods are `getConnection()`, `connectExternal(origin)`, `disconnect()`,
`retry()` and `selectInOs()`. Successful commands return admission snapshots;
UI polling uses the existing shell refresh, not a second window registry.

Snapshots contain `generation` (opaque decimal string), `state` (`disconnected`,
`connecting`, `connected`, `failed`), `selected` and `pending` (null or
`{kind:'external',origin}` / `{kind:'in-os'}`), `switching` and `error`.
Errors are TypeError messages `InvalidOrigin`, `UnsupportedTransport`,
`InOsUnavailable`, `Busy`, `NotDrained`, `CloseVeto`, `Stale`, `Exhausted` or
`Transport`; allocation/admission `Capacity` is a RangeError. Origins normalize
DNS case and default ports. Current transport supports HTTPS DNS only, with
normal certificate validation; HTTP, IP literals and credential/path/query/
fragment selections reject. Native HTTP and browser requests share authority
validation while browser path/query/fragment behavior stays unchanged.

Selection retains the old server/generation while closing apps sequentially
through their ordinary flush/veto callbacks and full producer/renderer/FIFO
retirement. A veto or queue failure preserves the old generation. Opens queued
before selection carry that generation and cannot launch during/after its
replacement. Only after the last app retires are file clipboard/history and
feed ownership reset. App URLs and feed-origin observation use the selected
origin. A real accepted feed `connected` event establishes `connected`;
disconnection shows `connecting` with `Transport` while its existing retry runs.
Selecting a URL alone is not a successful server handshake. Factory resource
failure is not labeled a network failure. InOs explicitly rejects as unavailable
without closing the current external session. Native backend port and live
selection/rendered guest validation remain active requirements.

Remote checks: 3 connection-policy tests plus the complete app suite,
3 actual exported-boundary/production-owner suites, 18 browser-service tests
including the shared-authority corpus, all 4 app C++ objects, the integrated
bare ARM kernel/eight C++ objects, and architecture policy pass. Current logs:
`connection-policy-green03.log`, `connection-owner-green05.log`,
`connection-origin-conformance01.log`, `connection-cxx02.log`,
`connection-kernel-check04.log`, `connection-architecture02.log` in the same
ignored remote artifacts directory. Earlier failures remain there: initial
missing API, lockfile/preparation errors, an overbroad factory-error state,
and a test fixture that assumed a fixed app URL. These are host/native contract
and compile results; they do not qualify live server selection or native hosting.

Connection revision followup: `AluminOSDerp::connection_revision()` reads a
native scalar without allocation, rendering or JavaScript. The shell metadata
signature should include it, so its existing tick emits `aluminos-shell-state`
on status changes. Repeated connected/disconnected events and stale callbacks
do not increment it. No extra event name, timer or status-only full redraw is
needed. ARM app/owner suites, architecture policy and all four app C++ objects
pass; logs `connection-revision-{red01,green01,owner01,architecture01}.log`
and `connection-revision-cxx01.log` retain the check scope.

URL admission review fix: the validated selected URL is now prepared before
open/reopen admits a window or consumes history, then retained by the typed job.
Both initial allocation and URL-growth allocation reject as Capacity. A native
owned-value guard also releases a stale job's URL/target under its allocator
mask; selection replacement drops old native session data under that mask.
Actual allocator rejection tests cover open and reopen, unchanged window/factory/
history/server state and later retry. `connection-url-allocation-red02.log`
fails against the previous admission path; red01 retains an overly broad test
allocator failure, not a URL-specific result. Current owner/export suites and
policy pass in `connection-url-allocation-green{02,03}.log` and
`connection-url-allocation-policy02.log`.

The genuine native storage/editor/media core is now staged separately; see
[NATIVE-BACKEND.md](NATIVE-BACKEND.md) for exact native/real-server checks and
remaining frontend/guest integration. Its finite contract does not activate InOs.

The native guest launcher accepts explicit ARM `--candidate id@sha256` for
reviewed opt-in inputs. It records the choice/store and delegates authentication
to the existing xtask trial freezer; the default remains d931. Malformed inputs
and x86 candidate overrides reject before launch. Six ARM wrapper/platform
controls pass in `native-candidate-green01.log`; the preceding missing-provenance
field failure remains `native-candidate-red01.log`.

Production shell identity fix: connection control now checks the actual
attached `State::shell_view` and composition stop state through
`State::is_shell_view`, rather than expecting a Registry Shell window. The
production composition intentionally has only the boot Browser window; its
shell overlay is an attached view. The owner regression now adopts Browser1
into a Registry starting managed views at3, then executes the actual production
`attach_shell` and identity accessor extracted by the crate's build helper.
No fake shell window is inserted. It verifies connection demand/get and command
admission, wrong/unattached identity, and rejection after detach or composition
stop. The scanout-image branch is explicitly unsupported in this host fixture;
no full hardware-composition claim follows.

Actual ARM red02 reproduces Stale after successful production attachment; green02
passes the corrected owner regression. Existing boundary/feed tests pass, as do
architecture policy and the linked bare ARM kernel/eight C++ objects. Raw files:
`shell-attachment-{red01,red02,green01,green02}.log`,
`shell-attachment-policy02.log`, `shell-attachment-kernel01.log` under the same
ignored remote artifacts. red01 is a test include/import setup failure;
green01 retains a fixture view-order mistake caught after the authorization fix.
Live selector acceptance remains the next guest gate.

Physical harness display followup: native app launch/replay now reuse the UX PPM
parser and scale input only after current public viewport/output-mode matches
real scanout. The finite fixture supports 1024×768, observed 1280×800 and
1920×1080; app/glyph regions and content requirements remain unchanged.
`native-geometry-red01.log` reproduces the old full-HD rejection; 21 oracle and
7 platform/geometry controls pass (`native-geometry-green03.log`,
`native-geometry-platform02.log`). Executed helper copies now include the actual
UX parser and replay firmware helper, failing on a missing helper.

Actual live-launch01 was deliberately stopped after the public viewport/scanout
proved1280×800 outside its frozen two-mode harness. No app input occurred; raw
source, image/candidate/asset manifests and stop reason remain. Offline replay
qualifies only the rendered primary/overlay. Corrected cold live-edit02 uses the
same authenticated image/candidate and normal copied frontend; original text
renders and physical input produces a real edit200 and visible saved text.
The append test fails: only the new line is saved, with the original replaced.
The exact failed result, host bytes, ordered keys, captures and helper SHA remain
in `artifacts/derp/live-{backend02,edit02,media02}`. DOM selection was not observed;
no append/selection or whole-editor acceptance is inferred from native key ACKs.

Additive snapshot contract: `inOsAvailable` is a boolean, default false. UI must
treat a missing property from an older bridge as false. Native composition may
publish true only after actual authenticated frontend + typed Library + route
installation. Preparation of a bundle alone does not set it. The transition
increments the existing connection revision once; no timer or new event exists.
Selection rejects `InOsUnavailable` while false. An admitted native switch uses
the same close-veto/drain protocol and remains Connecting until a real native
feed/dispatch completion establishes Connected. Default builds leave the
capability false. An explicitly authenticated copied frontend now installs an
actual native Library over an initially empty volatile RAM root and the local
request route before publishing true. This is real in-image dispatch, with no
outside backend or TLS/network claim for the reserved logical origin.

ARM policy tests: `native-capability-{red01,green01}.log` (five connection tests),
`native-capability-boundaries01.log` (actual default-false owner composition,
false/true scalar conversion model and unchanged 80-byte ABI/origin offset32),
`native-capability-policy01.log` and `native-capability-kernel01.log` (bare ARM
kernel/native C++ link). All remain under ignored `artifacts/derp/`.

Native installation/selection composition tests pass in
`native-install-green02.log`: actual production State installation, rejected
Library allocation leaving availability false, retry, namespace allocation
rejection before any close, close veto, native app URL, and old-generation drain
through both body and terminal acknowledgement. The same shared Registry owns
the windows. Namespace allocation now precedes close/drain; stale switch jobs
cannot clear a newer ticket's queued state. Native installation clears a now
obsolete InOsUnavailable error, with a retained red/green regression in
`native-capability-stale-error-{red01,green01}.log`.

The actual 66-file copied frontend builds into the ARM kernel with its explicit
manifest pin (`native-install-kernel01.log`). The native root starts empty;
remaining preferences, initial file population, meaningful editor/media workflows and live
rendered selection remain required gates. This component is not a complete
copied backend or guest-hosting qualification. The initial online test attempt's
crates.io DNS failure remains in `native-install-red01.log`; cached offline tests
use the retained `native-install-green02-Cargo.lock` and existing pinned toolchain.

Native launch inputs are explicit opt-ins: `run_native.py --native-assets ROOT
--native-manifest MANIFEST --native-sha256 SHA` authenticates frontend assets;
optional `--native-library ROOT --library-manifest MANIFEST --library-sha256 SHA`
authenticates separate initial files. Both sets are all-or-none, and Library
requires frontend. Ambient bundle variables are cleared; invalid inputs reject
before creating output or starting Cargo. Kernel build independently repeats
bundle authentication and owns compiled copies. `command.json` retains the
input pins. The existing launcher interaction still qualifies External launch;
embedding inputs alone does not qualify InOs selection or native hosting.

Spark3 `artifacts/derp/native-inputs-green01.log` retains all eight transport/
platform controls, including actual launcher explicit-input forwarding,
ambient stripping and partial/wrong-hash rejection before Cargo. The Cargo
transport fixture starts no VM and preserves production ARM host admission.
