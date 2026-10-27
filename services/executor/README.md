# Bounded native executor

`no_std`, allocation-free owner dispatch shared by native consumers. `Task` is
an owned opaque capture with run/destroy callbacks; it is not browser-specific.
`NativeServices` supplies actual context, masking, polling and compare/park wake
services. Its unsafe contract and task-transfer requirements are unchanged from
the browser owner runtime (ADR 0065).

`Runtime` and `Activation` require immortal storage. Capacity includes active
callbacks and pending retirement. Queue dispatch selects the oldest eligible
token, not the earliest deadline. Cancel and quit defer destruction to the
owner, outside every state borrow and mask. Nested pumping and returning quit
preserve active stacks; shutdown requires stopping/joining producers followed
by an owner drain. The activation cannot reset.

This crate does not supply threads, a scheduler, lifecycle/restart policy, C
exports or a closure allocator. `queue::Queue<T, N>` remains a safe typed store;
the opaque callback API requires its documented unsafe ownership transfer.
Browser exports and `BrowserTask` compatibility live in
`personality/browser-runtime`.
