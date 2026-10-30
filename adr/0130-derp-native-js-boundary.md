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
