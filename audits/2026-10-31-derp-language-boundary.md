# Scoped derp language-boundary review

Reviewer: parent, independently of the worker author. Scope: generic binding
factory `7ba89d6` and derp boundary `3407ae1`, with the parent stop-admission fix.
This is not a full milestone audit or in-guest app acceptance.

The native service interface owns typed Windows/Desktop/Registry borrows. It
adds no process, address space, daemon, native byte protocol, POSIX shape or
framebuffer access. C ABI structures are a language boundary in the same image,
not transport between native services. View admission and monotonic close tokens
preserve lifecycle identity, not security separation.

Reviewed unsafe sites cover the owner-gated UnsafeCell, Sync contract, bounded
borrowed UTF-8/array ranges and caller-owned output buffers, plus exports and
tests. Output capacity is checked before consuming ready; copies do not retain
foreign pointers. The actual owner and valid aligned/nonaliasing C++ ranges are
unsafe backend/caller obligations. The initial review covered34 runtime/12 test
tokens; the resolved-target addendum below brings these to40/16. The parent
stop-admission fix adds no unsafe operations. Concrete kernel ownership still needs
verification when its adapter exists.

The native allocator mask ends before the reentry gate releases. No JS callback,
event-loop pump or synchronous network poll may span a native borrow. JS callback
references live in traced object properties; long-lived native function captures
contain numeric identities/tokens, static names and function pointers. Ordinary
browser views do not install derp bindings; engine archives remain unchanged.

Close waits for asynchronous flush using Promise.all. Successful flush queues
owned stop work; only a non-JS completion after native producer-stop proof can
remove the retained window. Surface/DMA retirement remains embedding-owned. The
parent reproduced a queue-full failure that left Closing state behind, then
added cancellation on failed admission and an ARM retry regression. The native
queue's error contract must mean no stop work was admitted.

Read worker owner-check and synchronous-removal negative controls, queued-close
tests and ARM compile evidence. Parent ran the updated actual-export test on
ARM spark-3 in `~/Projects/AluminOS-parent-apps-review` using separate red/green
target directories; the retry case fails before the fix and the full boundary
test passes after it. Coordinator raw data stays under ignored
`target/parallel-arm-integration/derp-boundary-review/`.

Open: concrete kernel adapter, genuine JS callback/GC behavior in a live app,
native close/drain and retained-reader proof, launch metadata resolution, paste,
picker/export, restart and media consumer integration. Host fixtures prove none
of these guest outcomes. No Linux-relative performance claim or complete
I1–I12 audit is made.

Resolved metadata addendum: parent reviewed `2235aed`, including the new borrowed
40-byte C input, scalar flag/UTF-8/length checks, normalized path and semantic
kind validation before an owned Target reaches the backend. The six new unsafe
source tokens and four test tokens extend the same caller/owner obligations;
no borrowed ranges escape and no second Registry appears. Parent ARM regression
found legacy openRoot rejected by the stricter nonempty-file rule; both legacy
Rust entry paths now validate the empty root as Directory. The actual C ABI test
fails before that fix and passes after it, along with eleven app tests. Ready's
directory tag matches the original server's `folder`. Both additive C++ objects
were recompiled on ARM with the authenticated compiler/cache and current shell
header. Raw data stays under
`target/parallel-arm-integration/derp-resolved-boundary-review/`; the concrete
kernel adapter and actual guest lifecycle remain outside this source review.

Concrete adapter addendum: parent reviewed the fourteen production and nine
test unsafe tokens, affine task capture transfer/rejection, caller-owned shared
Registry, explicit NeverStarted rollback, partial-start retry and non-JS stopped
completion. Foreign factory/stop/query calls end every Windows/Desktop borrow
and native mask. Mutation notification ends composition borrows before touching
render/input state; read-only requests do not redraw. The C++ adapter consumes
the factory's producer state and rooted retirement proof rather than treating a
failed load or suppressed publication as stopped.

Parent ARM app/boundary/production-module tests, host media input tests, real
TLS/SSE concurrency test and integrated bare kernel check pass. The kernel check
compiles all eight additive shell/app objects with the pinned ARM closure and
current headers. Review data is retained under the same ignored parent boundary
review directory. The concrete adapter is linked but not activated by this
checkpoint; actual native app launch, callback/GC and close/drain interaction
remain required guest gates. This accepts the source scope, not full app parity.

Activation followup wires one-time initialization before shell construction,
nonblocking poll outside native borrows and the exact `derp` name to native
application role1/request_root. Its one new unsafe attribute exports only a
scalar; it adds no pointer/callback lifetime. Parent reviewed this small hook;
the actual physical launcher regression must still demonstrate the app's own
view and rendered content, beyond successful task admission.

Reopen followup: the primitive export adds one unsafe attribute (runtime41),
without pointer conversion. Admission validates the source view before an owned
task captures the closed app identity. A fresh view reuses the shared Registry's
saved geometry; NeverStarted rollback retains history, and partial producers
retain the stop/drain requirement. Parent ARM policy, exported-boundary and
actual owner-module tests pass, including queue rejection and failed-start retry.
Physical shortcut/reopen acceptance remains a separate guest gate.

File clipboard followup adds two bounded caller-owned output methods and a
primitive completion export (runtime53/test18). Every path read rechecks the
snapshot generation; no borrowed clipboard reference escapes. JavaScript uses
an opaque decimal string for all64 generation bits. Failed or stale completions
preserve cut state, including replacement selections, and live Closing views
can complete pending flush work. Parent ARM exported-boundary/owner tests and
policy pass; the retained forced-success mutation fails. Actual cross-window
transfer remains a frontend and guest requirement.

Pending-close observation followup explicitly tests transfer completion through
the actual export while its live window is Closing. Rejecting Closing sources
fails that ARM regression; restoration and the production-owner test pass.
Bounded C++ diagnostics record only native view/count/generation/cut/result data
after typed calls. No pointer contract, unsafe ceiling or native behavior changes.
Parent output stays under ignored
target/parallel-arm-integration/derp-clipboard-observation-review/.

General realm invocation followup names the existing owner-only rooted-Document
callback preparation/cleanup as `aluminos_shell_v1_invoke`; request_close delegates
without changing its status or cleanup semantics. Callers still end every native
borrow/mask and retain their owned payload through the static callback. Parent
source review and integrated ARM bare-kernel/eight-object compile pass. This
publishes a language-boundary helper, not broker/event delivery acceptance.
Output: ignored target/parallel-arm-integration/realm-invoke-review/.

Explicit create/reopen focus followup: only a successful Running factory result
resolves its existing Registry window and requests native seat focus, after the
composition borrow has ended. NeverStarted and Draining results do not focus.
The parent runs the actual production-module ARM test against the old source:
the new live-target assertion fails, then passes with the four-line change.
The boundary test and integrated bare-kernel check also pass. No unsafe ceiling
or registry authority changes. Output is ignored
target/parallel-arm-integration/derp-create-focus-review/. This publishes explicit
focus intent; preservation of an active shell editor during unrelated metadata
changes remains a separate input-owner policy and guest gate.

Feed consumer followup: parent reviewed the5 new kernel and12 language-boundary
unsafe tokens. Observer exports admit only owner-local scalar bookkeeping;
borrowed UTF-8 is bounded and copied before policy admission. The two foreign
calls use a retained owned Delivery or a revalidated request identity after every
native borrow/mask ends. The C++ invocation payload is call-local and synchronous,
with the existing rooted-Document callback context. No GC pointer, borrowed event
range or native composition borrow survives in a queued task. Lease handoff
requires observed request completion plus a later owner task, or the separately
qualified full stopped-view proof; JavaScript requests that work only.

Independent ARM policy, actual-export and production-owner suites pass. A
consumer mutation omitting observed finish releases the producer before native
completion and fails; restoration passes. All eight C++ objects/bare kernel and
the copied frontend build pass, including the real Effect finalizer/retry tests.
Eight feed/native source hashes match actual four36. Its four physical directory
navigations have matching per-view retained/overlay/QMP captures, inspected by
the parent. That run still fails unsupported primary Reload; later four38 retains
an intermittent Loading failure. Primary ordinary progress, leader veto/close,
live unsubscribe and reliable lazy-view readiness remain open guest gates.
Output: ignored target/parallel-arm-integration/derp-feed-review/.
