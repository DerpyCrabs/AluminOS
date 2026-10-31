# Native executor ownership and admission

`no_std` owner dispatch shared by native consumers. `Task` is
an owned opaque capture with run/destroy callbacks; it is not browser-specific.
`NativeServices` supplies actual context, masking, polling and compare/park wake
services. Its unsafe contract and task-transfer requirements are unchanged from
the browser owner runtime (ADR 0065).

`Runtime` and `Activation` require immortal storage. The original `new` and
`with_native_capacity` policies remain allocation-free and bound all owned
captures, including active callbacks and pending retirement. Browser owners use
`with_memory_backed_foreign_capacity`: inline foreign slots spill into fallible
allocator-backed metadata as needed, without another numeric foreign-task cap.
Cancelled captures remain owned and are never silently dropped to make room.
Queue dispatch selects the oldest eligible
token, not the earliest deadline. Cancel and quit defer destruction to the
owner, outside every state borrow and mask. Nested pumping and returning quit
preserve active stacks; shutdown requires stopping/joining producers followed
by an owner drain. The activation cannot reset.

Native completions retain their separate, preallocated reservation and active
ownership quota. Foreign spillover cannot occupy those slots; native admission
does not allocate even when foreign metadata allocation fails. Metadata failure
returns the exact capture from the try API without publication; the void/timer
ownership-transfer ABI remains terminal on genuine allocation failure.

Memory-backed admission allocates under the runtime metadata mutex and local
IRQ mask. The allocator's internal lock must be innermost: it cannot call back
into Runtime/Host, schedule, invoke foreign code or unwind. Callers must not enter
Runtime with that allocator lock held. BrowserOwner uses the retained coherent
global heap, whose metadata path does not call executor services. No queue
iterator or state guard spans run/destroy, poll or wait.

This crate does not supply threads, a scheduler, lifecycle/restart policy, C
exports or a closure allocator. `queue::Queue<T, N>` remains a safe typed store;
the opaque callback API requires its documented unsafe ownership transfer.
Browser exports and `BrowserTask` compatibility live in
`personality/browser-runtime`.

Run `cargo +nightly-2026-10-26 test --locked --offline --manifest-path
services/executor/Cargo.toml -j2`. The memory-backed tests retain an old-policy
capacity-fatal control, exercise more than 1,024 live timers plus cancelled
captures, concurrent Send producers, reentrant retirement, the native reservation,
and actual allocator rejection with unchanged capture ownership and no publication.
