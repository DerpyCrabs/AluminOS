# ADR 0096: reusable bounded native executor

Status: implemented as an architectural extraction. No scheduler, browser,
benchmark or guest performance improvement is claimed.

The existing browser owner queue is a native execution primitive. Its runtime,
activation and safe typed queue now belong to `services/executor`, independently
of the browser personality. The native crate has no dependencies, allocation,
architecture dispatch or C exports. `Task` names the existing repr(C) opaque
capture/run/destroy triple. `Runtime` and `NativeServices` keep their existing
contracts. The browser personality retains its export macro and compatibility
reexports, including `BrowserTask = Task`; existing Rust and C consumers keep
their source and ABI shape.

This is a move, not a queue redesign. Dispatch still chooses the oldest eligible
token. Timers, cancellation, token exhaustion and terminal capacity rejection
are unchanged. Capacity includes active callbacks. Only the owner invokes run
and destroy, outside the state borrow/mask. Quit remains irreversible and
returning; active nested callback/destructor stacks complete before deferred
retirement. Producers must stop/join before the final owner drain. Epoch-based
compare-before-park wait and poll contracts, immortal activation, sole-CPU
cooperative context and interrupt exclusion remain required. No additional
unsafe authority or broader concurrency guarantee is introduced.

A safe closure submission API is deferred: the current callback transfer admits
non-Send captures under a narrowly documented owner/context contract, and the
crate has no allocator. A wrapper needs its own lifetime, destruction, panic and
producer transfer design. This extraction introduces none of those policies.
The typed Queue remains safe and usable without opaque captures.

Canonical executor owner tests cover wait, ordering, capacity, cancel, nested
pump, fatal boundaries and returning quit. The browser compatibility suite also
retains the C export macro instantiation. Focused verification uses only Sparks,
pinned nightly-2026-10-26 and at most eight jobs. This provides crate-level
contract coverage, not integrated guest acceptance.
