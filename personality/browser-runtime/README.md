# Native browser owner queue

Thin `no_std` browser ABI adapter over `services/executor`, without an allocator.
`BrowserTask` aliases native `Task`; `Runtime`, `Activation`, `NativeServices` and
`queue` are compatibility reexports. Parent integration:

1. Implement unsafe `NativeServices` with actual native context/owner identity,
   IRQ/allocation mask, monotonic milliseconds, event polling, compare/park and
   notify, and terminal fatal for invariant failures. See trait safety contract.
2. Construct `Runtime::<Backend, CAPACITY>::new(&BACKEND)` on the engine owner;
   place it in image-lifetime storage before accepting any capture.
3. In a dedicated module invoke
   `export_browser_runtime!(BROWSER, Backend, CAPACITY, early_fatal)` once and
   `BROWSER.install(runtime)`. Early fatal has signature `fn() -> !`.

The revised API exports the six queue functions plus the owner-only
`uint32_t aluminos_browser_v1_quit_requested(void)` query (0 or 1).
`Runtime::quit_requested(&self) -> bool` is its typed equivalent.
`NativeServices::exit_owner` has been removed. Ordinary quit returns: it sets an
irreversible flag and wakes the owner. Dispatch returns on quit and retires queued
captures only when all active callbacks/destructors have returned. It never
abandons the caller's stack. Close/view/VM/thread cleanup remains caller-owned.

The coordinated C++ changes from
[evidence/browser-quit-contract.patch](evidence/browser-quit-contract.patch) are
applied and rebuilt in the pinned [browser-quit layer](../../toolchains/cxx/browser-quit/README.md).
Use that layer with the returning pump; historical archives retain the old loops.
Core exec/pump observe quit; Web
quit uses Core's actual quit path; Web spin_until has an explicit terminal
unsupported boundary, separate from ordinary quit. See
[ADR 0065](../../adr/0065-native-browser-owner-queue.md) for the lifecycle contract.

Post-quit enqueue still transfers ownership without inline destruction. Stop/join
producers and dispatch once more on the owner before releasing any capture
resources. Capacity includes active callbacks and pending retirement; overflow is
terminal, not recoverable rejection. Activation is immortal and cannot reset.
Network/presentation and concrete native hooks remain parent work.

Run `python3 verify-spark3.py` only on Spark3. It runs red mutation checks before
host tests and x86 freestanding compilation, at most eight jobs. Evidence includes
source hashes and exact commands. Use pinned nightly-2026-10-26. Mutations target the shared executor source.
No local build or VM is needed.
This is not a linked C++ browser test or a boot acceptance claim.
