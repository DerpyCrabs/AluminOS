# ADR0081: native browser seat and system preedit integration

Status: IMPLEMENTED, source review and real x86 interaction acceptance pending.

The prior guest now renders the real host HTTPS document. This step transfers the
same two authenticated NativeInput devices into the browser owner rather than
running the standalone input smoke. Browser includes test-input; the build gate
permits input+network only for Browser. Other mutually exclusive images remain
separate. ARM is unchanged and unbuilt.

BrowserOwner owns one permanent system Interaction, with the six ADR0080 exports
bound to actual owner/Host checks. There is no C++ clipboard or app IME. Calls and
owned-batch allocation/destruction use the real mask; foreign callbacks/releases
run after every native mutable borrow and mask has ended.

`browser_input::Seat` copies complete native reports under the mask, applies
system window routing, translates body coordinates (36-pixel title) and retains
scalar commands. Title dragging never injects application button presses. A
content press retains its release outside the body. Two-sided modifier state is
independent. Event loss fails the finite test rather than fabricating releases.
The pending queue is bounded to 1024 commands and new input is polled only when
it is empty. One command is dispatched as an owned browser-queue task. BUSY
leaves it queued for retry; other unexpected errors terminate. System-consumed
text never also enters the legacy scalar path. Unconsumed navigation uses pinned
LibWeb key codes with scalar=0. No callbacks occur under desktop/input borrows.

The actual frontend snapshot ABI is checked at compile time (104 bytes, session
32, caret 48, owned preedit 72). Snapshot text is copied while its genuine owner
is live; its release callback runs exactly once outside native borrows/masks.
Transient preedit is rasterized by the native trusted Font, clipped to the actual
view body and composited after desktop rendering. The retained browser image and
DOM are untouched. Missing caret geometry clears the overlay rather than inventing
an anchor. Snapshot synchronization follows every pump/input operation. Font
parsing is lazy at first composition and uses the existing owned heap; actual
memory/latency sufficiency is still a guest gate.

`toolchains/cxx/browser-interaction/combine-render.py` creates a new isolated
Spark2 derivative: authentic frozen Interaction LibWeb and entry, plus current
NativeView visibility/timer and Interaction implementation. NativeView and its
allocating Engine are both rebuilt. The old archives, pins and source stay intact;
all other LibWebView members are byte-compared. Immutable 76-archive inputs retain
updated hashes and prior source identities. No success stub is introduced.

## Focused evidence

Spark2 `/tmp/aluminos-browser-interaction-live-01`, max eight jobs. Four routing
checks pass; deliberately dropping all modifier bits on a single release fails
the independent-side assertion, then all four pass restored. Actual x86 release
check/link and unchanged layout verification pass. ELF:
`c3c2d6eb215095477631c78fb8ef2cddcaa43df48d52b986671b9eb1600412d1`.
All six real Interaction exports are retained. Main reserves 0x634b8 bytes plus
saved registers; the initial browser task remains a guarded 4 MiB owner.

Exact proposed ceilings: browser_input=5, browser_owner=11 (previous10),
browser_services=10 unchanged, browser_guest=39 unchanged, main=33 unchanged,
Interaction crate=21, pure routing tests=0. Source approval is not inferred from
compilation. Policy registration and actual native café/preedit/copy/paste/scanout
remain pending. No guest was run for this integration yet.

## Review correction: ordinary user rejection

The first source review found P1: fresh clipboard Paste (4), empty Undo or
cancelled beforeinput (13) were treated as terminal. `disposition` now separates
Completed, Rejected(status), and Busy. Stale session (1), clipboard unset (4), and
edit rejection (13) are consumed once, logged as rejected, never retried or sent
through legacy input. The next snapshot synchronizes current focus/preedit and
subsequent input remains available. BUSY still retains the front command; invalid
ABI/invariant results remain errors. No rejected edit is called a successful DOM
mutation. All foreign calls and releases retain their reviewed mask boundaries.

Spark2 rejected-status mutation reproduces a failing assertion; five focused
tests pass restored, then actual x86 link/layout passes. Frozen corrected ELF
`interaction-rejection-kernel.elf` SHA256
`a1c9dea4035ed2a20e0753a716c48d63112e1e1e8ef7bc6f3d225f5ac46c5a3d`.
Unsafe counts unchanged. A prepared disposable guest will exercise unset Paste,
empty Undo and a real page-cancelled beforeinput, then caf/acute/e and clipboard.
It retains an unavailable acceptance gate; no guest result is yet claimed.

## Polling correction after the first input guests

The first two diagnostic guests render the real HTTPS page but time out at the
preedit barrier after 23 acknowledged QMP actions. The scalar trace confirms
early input-service entry but no frontend dispatch; it does not by itself prove
device pending state. Both terminal failures remain under
`tests/browser-input/evidence/{guest-01,trace-01}`.

Source inspection finds input collection after the blocking `dispatch_one`
return, unlike network polling inside `NativeServices::poll`. Input must remain
serviceable even with no runnable engine task. The native poll hook now collects
device batches and schedules one delivery through the existing owned queue.
Polling never invokes the frontend. The immortal owner capture is reserved until
the queue destroys it after execution or cancellation. Nested polls cannot queue
another delivery while that callback is active. All frontend calls retain the
existing borrow/mask boundaries; ordinary rejection semantics are unchanged.
BUSY retries are queued with a 1 ms delay. Outer pump returns still synchronize
the overlay after engine focus/selection changes.

Spark2 `/tmp/aluminos-browser-input-queued-01`: missing API red, six focused
tests green, and disabling the single-outstanding guard produces an assertion
failure. Actual x86 release link and layout check pass, ELF SHA256
`c644eab32248a63a74af6cc030e1041c08843eb229130216df48be8b1996bad9`.
New owner unsafe ceiling is 14 (+3: queue adoption and two immortal capture
dereferences); other ceilings unchanged. Source review and guest confirmation
of this correction remain separate gates.

## Confirmed runtime fault: mixed NativeView layouts

Queued polling did not remove the guest failure. Read-only QMP observes both
virtio input devices ready and event DMA advancing, but CPU RIP is the fatal
halt loop. The saved hardware frame reports error 0 and RIP
`ffffffff80155606`, in the genuine entry's `AK::Queue::enqueue`; its caller is
`aluminos_browser_entry_v1_pointer`. Entry computes the queue at NativeView+0xf8,
while the rebuilt class accessor returns +0x100. The inserted refresh-timer
member shifted the queue. With the old offset, the timer pointer appears as a
nonempty queue whose tail is null, causing the read at `fffffffffffea828`.
This is a confirmed mixed-object C++ layout fault, not device nondelivery.

The additive build recipe now rebuilds entry.cpp as well as NativeView.cpp and
Engine.cpp against the same exact overlay header. LibWeb's two notification
patches use forward declarations and have no NativeView-layout dependency;
their objects remain unchanged. No frontend editing semantics changed.
The old archives/pins remain preserved. New immutable selection lives on Spark2
under `build/x86_64-browser-system-input-02`; render.lock selects it explicitly.

Actual compiled-offset test: old entry 0xf8 versus class 0x100 fails; rebuilt
entry and class both 0x100 pass. Actual x86 link and unchanged layout checker pass,
ELF `23a1cf08bb44d3296ecb00ca2a5bc1da3eb34585aee584cf7a9d798674ca6eb8`.
Normal provisioning verifies the corrected archive bytes. Evidence is under
`tests/browser-input/evidence/{fault-guest-01,layout-01}`. Runtime confirmation
and final browser acceptance remain pending; no unsafe counts changed.


## Corrected-layout guest observation

The retained x86 diagnostic now passes actual baseline, acute-preedit and final
scanout barriers after 38 physical QMP commands. Viewed captures show transient
acute composition followed by café in both genuine Ladybird textareas and the
page's equality indicator. Earlier ordinary rejection cases survive. Evidence:
`tests/browser-input/evidence/layout-guest-01/README.md`.

The overall diagnostic remains failed on connection reset after acknowledged
host quit. This observation does not replace the pending fresh production Browser
acceptance invocation or its lifecycle/provenance checks.
