# Derp native JavaScript boundary

Status: accepted after scoped parent source review and ARM boundary tests.
Concrete owner/backend and in-guest integration remain unverified. No app
acceptance follows from this ADR.

The UI-only ShellView installs derpDesktop through ordinary JS NativeFunctions.
The unchanged browser never installs these bindings. Typed C++ callbacks convert
through a narrow C ABI into Rust Windows and the composition-owned Registry.
This is a language/allocator boundary, not a security or process boundary.

NativeServices checks the actual owner and supplies the native allocator mask.
An atomic gate rejects reentry before mutable state access. The mask restores
before the gate releases. No native borrow/mask spans a JS callback, event-loop
pump or network poll. Launch resolution queues an owned String for a native task.
The image backend owns that task, shared Registry and service lifetime.

Rust bounds UTF-8 paths at8192 bytes and clipboard arrays at1024 paths, copies
inputs while the foreign caller lends immutable ranges, and copies ready output
into a caller-owned8192-byte buffer. Output capacity is admitted before consuming
the ready handshake. No native allocation owner is released by C++ or vice versa.
The ABI relies on valid nonaliasing foreign ranges for the duration of each call,
as existing browser bindings do. Raw pointers are not guest authority handles.

Pending close tokens retain typed WindowClose values and monotonic scalar IDs.
Wrong-view, retired-view and stale replies are rejected; flush failure preserves
prior phase. JS finish_close(true) only queues NativeServices::request_close and leaves the
window live/Closing. The embedding stops/drains the producer on an owner task,
sets its native producer_stopped proof, then calls complete_close_after_stop
(which is not exported to JS). Duplicate requests and late vetoes are rejected.
C++ must never stop an engine recursively inside a native borrow.

JS event callbacks reside in traced object properties. Native function captures
contain numeric identity/index/token and static literal names only, never raw GC
pointers. Promise.all waits for asynchronous before-close handlers; failure vetoes
the close. Unsupported file transfer methods reject rather than claim success.
Paste/import/export/pickers still need genuine service implementations and gates.

The source budgets are34 unsafe tokens for the runtime/exports and12 for its
regression. Unsafe covers the NativeServices contract/Sync proof, admitted state,
UTF-8 input and output ranges, and C ABI exports. Tests use the actual exports,
owner/reentry rejection, bad buffers, clipboard ownership, flush tokens and
retired identity. These ARM Linux tests are not guest binding acceptance.

Parent review found a failed stop-queue admission left the window Closing and
prevented retry. If request_close returns an error without admitting work, the
runtime now cancels the policy/shell handshake and removes the pending token.
An ARM actual-export regression fails before this fix and passes after it. Data
is retained in `target/parallel-arm-integration/derp-boundary-review/`. Review
scope and remaining obligations are recorded in
[the boundary review](../audits/2026-10-31-derp-language-boundary.md).

## Addendum: resolved host metadata (scoped source review accepted)

The optional openResolved callable accepts the app's decoded host metadata, not
window geometry/identity. A40-byte C input lends path/media-type UTF-8 ranges
and two scalar booleans for one owner call. Rust validates8192/32-byte limits,
boolean tags, normalized path and directory/media consistency before queuing an
owned Target. Pdf/document/other retain their exact semantic kinds; no suffix
inference is used by this path. The existing open signature remains available.
NativeSource remains the sole window policy/Registry owner. Host metadata HTTP
is performed in the copied Effect4 frontend before native dispatch.

This adds6 unsafe source tokens for the new input-range adapter/export, for40
runtime tokens total; the actual-export regression now has16 tokens. ARM tests
reject inconsistent metadata and wrong flags and preserve parent queue rollback.
The C++ pair compiles with exact ARM flags, but guest installation is still open.
The parent reviewed the six-token input/export delta and the four-token test
delta, and reran the actual-export and eleven app tests on ARM. Review also
exposed an empty-path regression: legacy openRoot uses the open(path) entry,
which must validate its empty path as a directory while resolved file targets
remain nonempty. Both Rust validators now retain that contract; its ARM actual-
export regression fails before the fix and passes after it. Ready emits the
host's `folder` media tag for directories. Parent ARM C++ objects and raw
red/green results are retained in the existing parent review source and
coordinator `target/parallel-arm-integration/derp-resolved-boundary-review/`.

## Concrete composition adapter (review requested; guest acceptance open)

`kernel/src/derp_native.rs`, enabled by test-browser-shell, owns one Windows
policy and borrows BrowserOwner's shared Desktop/Registry. Shell startup calls
initialize after owner activation, before admitting launcher requests;
request_root admits owned work without inventing a window. poll schedules due
nonblocking retirement checks. No extra Registry or engine singleton is created.

The adapter retains at most32 owner captures and16 live app policies. A rejected
owner capture is reclaimed under the native allocator mask, outside composition
borrows. The active callback remains counted until executor retirement. Startup
allocates Registry identity then immediately invokes the factory without yield.
The explicit factory producer state alone authorizes NeverStarted rollback;
partial initialization must stop/drain. If cleanup admission is full, policy
rollback restores Loading and a later owner poll retries. Normal close remains
live/Closing until the factory's renderer join and FIFO callback barrier report
stopped. Only then does Rust commit removal and forget factory bookkeeping.
C++ profile cookies and LocalStorage survive app close/reopen in RAM;
SessionStorage remains per view. This adds no reboot persistence.

The concrete Rust source has14 unsafe tokens: immortal owner-local state,
NativeServices admission, authentic affine Box callback run/destruction,
fallible owner task transfer and exact owner-only foreign calls outside native
borrows/masks. The deterministic ARM owner test has9 tokens for its admitted
single-thread hooks, actual task execution and factory symbol fixtures. It
includes the production kernel module, asserts foreign calls have no native
borrow/mask, reenters a native callback during stop, and requires delayed proof
before removal. Three mutations fail: omitted NeverStarted rollback, omitted
rejected-capture destruction, and omitted partial-startup cleanup retry.
These are ARM Linux contract tests, not real renderer quiescence acceptance.
Raw results: dedicated Spark3 `artifacts/derp/owner-adapter-regressions01/`.

Compilation consumes the committed factory headers atcfcec95, with Embedding.h
SHA25650f3e587600037f8752e548519880ea9c9334a211ebc63d4a9f8376b38824542.
`compile.py --embedding-headers <committed-header-copy>` archives each header,
source and exact compiler command/hash. Four ARM objects compile in
`artifacts/derp/binder-build12/` (logbinder-compile12.log). The close wrapper
uses the committed owner-only generic realm-invocation function. The full linked
guest gate remains pending. This checkpoint does
not activate the kernel adapter automatically. Shell owns startup/launcher hooks.

The shell image build now also compiles and links the four additive app objects
in distinct OUT_DIR/derp, using the same explicit ARM NativeView compile command
input as the shell. Both direct compile_commands.json and the earlier copied
header-cache layout verify the pinned compiler hash. Integrated ARM check04 and
actual release image native-launch-red02 linked all eight UI/app objects; engine
archives were unchanged. Before startup/launcher wiring, the physical test waits
for actual QMP overlay/populated-body pixels, opens the launcher, then clicks the
Derp tile. Its expected rejection is retained in `native-launch-red02/`; no app
view was created. `native-launch-red01/` retained an earlier premature click and
is not treated as launcher-hook regression evidence.

External shell compile-command and asset inputs now invalidate Cargo's cached
build when their environment values or paths change. ARM cached-build regression
`apps/derp/tests/build_inputs.py <ignored-output>` first builds valid inputs,
requires each missing replacement to fail, and verifies restoration. Before the
fix, missing compiler commands incorrectly returned success using prior objects
(`artifacts/derp/build-inputs-red01/`). Afterward both replacements fail and both
restorations pass (`build-inputs-green01/`). This is build-input admission evidence.

Registry mutation notifications consume owner.composition_changed (shellac3c8bf):
open and NeverStarted rollback notify after all native borrows/masks end. Generic
NativeServices.with_windows compares the bounded live tuples and Desktop focus,
then notifies only after Windows/State borrows end. This also covers Closing,
veto, stop-queue rollback and completed close, without redrawing for reads/ready.
An outer native allocator mask may remain active; the helper makes no foreign
call. ARM production-module regression verifies12 notifications across these
transitions, none on reads, and borrow release before notification; disabling
its change notification fails (`owner-notification-red.log`), restored behavior
passes (`owner-notification-green03.log`). No unsafe budget increase.

## Typed closed-window reopen (review requested)

The native app's optional reopenClosed callable validates its live source view
and admits an owned Reopen(AppWindowId) task. The shared Registry reuses that app
identity and saved geometry while allocating a fresh, never-reused ViewId.
Factory failure explicitly reporting NeverStarted closes the attempted window
but retains its target/history for another retry; partial producers still require
normal stop/drain. Queue rejection does not consume the closed entry. Empty
history is a successful no-op, matching Qt. The copied Ctrl+Shift+T shortcut
only handles the key when this method is actually bound.

This adds one unsafe token for a primitive no_mangle export, taking the runtime
ceiling40→41. No pointer conversion or native capture safety contract changes.
The production owner adapter remains14 and its test9. ARM policy/actual-owner
regressions cover failed reopen retry, fresh IDs, shared app identity, queue
rejection, older-history reopen and rejected browser/retired sources. A mutation
using fresh-open rollback incorrectly loses history and fails; restored behavior
passes. Empty-history Err(Empty) also fails against Qt behavior, then passes.
Results: `reopen-history-red.log`, `reopen-empty-red.log`,
`reopen-owner-green03.log`,
`reopen-policy-green02.log`, `binder-compile14.log` in the dedicated Spark3
artifacts/derp. Actual guest Ctrl+Shift+T waits on the generic retirement fix;
contract tests do not establish guest reopen acceptance.

## Typed file clipboard snapshot (review requested)

Two owner-only output calls copy a bounded clipboard snapshot into caller-owned
storage: a16-byte generation/count/cut descriptor and each UTF-8 path through
the existing8192-byte TargetOutput buffer. Item reads require the same generation;
no native reference survives a call. Live-view and host-namespace checks precede
access. JavaScript receives owned strings and an opaque decimal generation string,
which preserves all64 bits without Number rounding. Completion accepts only a
scalar generation and boolean; failed or stale transfers cannot clear a newer
cut selection. Copy selections remain available after completion.

The runtime ceiling41→53 accounts for two admitted output methods/blocks, two
unsafe C exports/forwarding blocks, and one primitive export. Tests16→18 add
initialized caller storage and retired-view rejection. ARM actual-export tests
cover cross-window reads, invalid generation/index/buffer, failed completion,
replacement cut, invalid flags and retirement. Forcing failure to count as success
fails the regression; restoration passes in
`artifacts/derp/clipboard-boundary-{red01,green02}.log`. The four additive C++
objects compile against the pinned ARM cache in `binder-build15/`.
This is boundary evidence only. The copied Effect4 paste adapter and actual
cross-window guest transfers remain pending; paste/import/export still reject
until that adapter is installed.

Clipboard completion remains callable while its live view is Closing: async
flush owns the transfer until it resolves, before producer stop. The actual C
export regression exercises this explicitly. A mutation rejecting any pending
close fails (`clipboard-closing-red01.log`); restored boundary and production-
owner tests pass (`clipboard-closing-green04.log`) on the dedicated ARM runner.
No unsafe ceiling changes. Native binder observations record bounded view,
generation, count/cut and completion status without file paths; they run after
native calls return, outside service borrows. These observations distinguish
physical input admission from actual typed clipboard dispatch during guest gates.

## Bounded app event policy

The safe `apps/derp::feed` module owns document channels, subscription generations,
producer leases and bounded owned event mailboxes. It does not allocate windows
or Registry identities. Events preserve the server's type and optional
path/oldPath/newPath fields; no native JSON transport is introduced. Full mailbox
rejection is atomic. Caller delivery/recovery remains a separate native adapter
obligation, including explicit handling of the rejected event.

Scalar request observations rely on the pinned RequestClient's nonzero monotonic
IDs. Observer overflow quarantines ownership; clearing known IDs is insufficient
to authorize another producer. Live unsubscribe requires actual cancellation,
response completion and an owner FIFO fence; full window retirement requires
the existing producer-stopped proof. A JS acknowledgement is only a request for
that work, and a close veto keeps the producer lease intact.

Parent source review and independent ARM verification pass fourteen policy tests
and fourteen existing app tests. Removing the native stop-proof condition fails
the relevant ARM test; restoration passes. All new modules retain the crate's
forbid-unsafe rule. Output stays in ignored
target/parallel-arm-integration/derp-feed-review/. This accepts policy only;
installed C ABI observers, owned realm delivery, cancellation/fence behavior and
four genuinely usable windows still require independent review and guest gates.

## Bounded app event-sharing consumer (source checkpoint; guest gate open)

The copied app can opt into an additive UI-only native feed capability. Legacy
Qt and ordinary browser paths remain unchanged. One document-lifetime control
callback and local data refcount replace per-window fallback EventSources only
when the complete native capability is present. The original Effect SSE
acquire/use/release and5–60s retry algorithm has an explicit stopAndWait result:
its fiber exit, including reconnect interruption and EventSource finalizer, must
precede a native drain request. Unsubscribe is not completion proof.

Native service calls carry owned typed event fields; C ABI EventInput is72bytes
(four synchronous UTF-8 borrows plus optional-field flags), ResultValue24bytes.
Opaque channel/subscription/lease IDs are decimal strings in JS. No JSON/native
byte protocol, network-native RPC, process or second Registry is introduced.
All conversion enters the existing actual-owner/reentry/native-allocator gate;
callbacks on retired or non-app views are rejected. Input ranges remain borrowed
only until owned bounded Event construction. Absent nonempty fields and unknown
flags reject before publication. Native methods and global objects stay immutable.

The producer owns one lease and at most16 recipient channels with8-event
mailboxes. Publication preflights every recipient, rejecting atomically on full.
Capacity is reported as a native RangeError; recovery requests a bounded resync
flag, drains the old source and reconnects. The next connected event and the
existing resync-required full-cache invalidation are admitted atomically. No
per-window fallback or unbounded rejected-event queue hides the rejected delta.

The profile's optional start/finish callbacks retain only view/request scalars.
At most64 request records are admitted, and overflow or conflicting ownership
quarantines the lease. Finish cleanup needs no Registry lookup after close.
Only full stopped-view proof clears quarantine; an empty partial set cannot
allow handoff. A native task validates every request against its current
view/channel/lease before cancellation AND response_finish outside all native
borrows. Native observed completion plus a later owner FIFO task establishes
live drain; a JS callback, EventSource.closed, or invoke return alone does not.

A feed pump task is adopted before taking an owned Delivery, so queue rejection
leaves the exact mailbox/control value untouched. Delivery then revalidates
recipient and epoch before generic realm invoke, outside every native mask and
State/Desktop/Windows/feed borrow. C++ holds a call-local typed native payload
pointer during invoke; it never queues that pointer or retains a GC object.
A failed realm invocation quarantines the producer instead of granting a new
one. Actual close-veto retains the source; only an admitted post-flush native
Stop revokes publication, followed by the existing full factory-stopped proof.

Exact new production unsafe tokens: kernel/derp_feed.rs5 (two primitive observer
exports, one foreign declaration block, two owner-only calls), personality/
derp-desktop/feed.rs12 (bounded borrowed conversion and primitive exports).
Existing runtime53, boundary18 and kernel/derp_native14 stay unchanged. Tests
add7 in feed_boundary and4 in the production owner harness (9→13). The safe
app policy remains forbid-unsafe. Parent source review of these sites is complete;
ARM policy/boundary/owner/C++ checks do not substitute for the four-usable-view,
primary HTTP/input, leader veto/close and actual transport-drain guest gates.

Independent ARM verification passes15 feed-policy and14 existing app tests,
the exported boundary/production-owner suites and all8 C++/bare-kernel compilation.
Removing the consumer's observed-finish condition releases its lease prematurely
in the actual owner-module regression; restoration passes. Removing the bounded
resync flag loses the required invalidation and also fails. The copied frontend
passes5 frozen-bridge,2 real Effect-finalizer and1 actual-client tests plus a Vite
build in a separate parent-owned reference copy. Output remains ignored under
target/parallel-arm-integration/derp-feed-review/.

## Native resource transfer followup (2026-11-01, pending independent review)

Optional typed `AtomicTransfer` and Library transfers publish a fully owned
namespace draft without adding a protocol or privilege boundary. The app/web
personality prepares copied rename/copy replies and per-stream path events before
mutation. Event bytes remain owned through backpressure, returned delivery and
the actual Body acknowledgment; generation stop/terminal acknowledgment retire
only matching records. No BrowserOwner, worker, engine or window registry changes.

`apps/derp/tests/native_transfer.rs` adds exactly7 test-only unsafe tokens: the
same GlobalAlloc implementation and exact System alloc/realloc/dealloc forwarding
used by existing filesystem and route tests, with one selected allocation returning
null. All assertions run after disarming. No production unsafe token is added;
`file_transfer.rs` has budget0. Independent parent source review remains required.

## Read-only clipboard query review (2026-11-01)

The production read-only Rust port borrows the existing Windows and Registry;
it introduces no unsafe operation or registry. The included owner fixture adds
one unsafe block calling the existing metadata/item output API with synchronous
stack descriptors and a disjoint caller-owned byte array. Demand and exact
queries retain their existing pointer/lifetime contract. Allocation counting
and rejection surround the actual production Backend, and are disarmed before
assertions. Mutable composition detection remains unchanged.

Reopen diagnosis adds one private, pointer-free C export
`aluminos_derp_v1_reopen_trace(view, stage, status)`. Only nonzero views,
begin/status0, and live/result status0-or1 are accepted; invalid input does
nothing. The original live guard, native request and promise result are each
computed once. The trace export grants no app/window authority and introduces
no process protocol. This explicit linker entry raises runtime.rs's unsafe
budget by one; there is no new unsafe block or pointer conversion.

The backend enables output only through the existing verbose diagnostic policy.
Root writes a fixed-size, caller-owned request observation; Runtime releases its
native allocator guard before output. Nested busy observations are omitted while
an outer guard remains live; no pending diagnostic state or logging from guard
destruction is introduced. No allocation, owned task or new registry is added
for observation. Runtime's existing unsafe Sync contract is unchanged.
The production logger reads scalar connection context under its
own short mask, releases it, then performs direct non-reentrant kernel logging.

Queued Reopen jobs retain the source view for diagnosis. Generation, connection
and native revision rejection still precede every window/factory admission.
Successful freshness checks proceed directly to admission; diagnostic output is
after the admission borrow ends. All original Results, capacity failures,
completion ownership and lifecycle behavior remain authoritative. These receipts
locate the failed CtrlShiftT boundary; instrumentation is not a reopen fix.
