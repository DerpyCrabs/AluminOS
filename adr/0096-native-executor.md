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

## SMP metadata follow-up (2026-10-28, ADR0116 draft)

The earlier sole-CPU exclusion description is superseded for queue metadata by
an acquire/release spin mutex. Local IRQ masking remains per CPU. Only the fixed
owner consumes entries and runs/destroys captures; ordering and capacity semantics
above are unchanged. Task remains non-Send: unsafe foreign transfer authenticates
payload/dependency lifetimes; Rust cross-CPU payloads require Send. Owner-local
captures need not be transferable. No callback or scheduler hook runs under the
metadata lock. The native backend must synchronize notify with owner wait and
provide the actual remote wake. BrowserOwner now accepts authenticated Homes
as well as its original Local scheduler; the real-owner focused guest verifies
64 transfers and CPU0 WFI/SGI wake (ADR0117, stage4-browser-owner.json). This
does not claim full Ladybird engine execution or benchmark acceptance.
Evidence and measurements are under tests/runtime-performance/smp/ and ADR0116.
