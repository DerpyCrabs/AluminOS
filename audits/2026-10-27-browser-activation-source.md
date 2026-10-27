# Native browser activation — independent source review

Date: 2026-10-27. **Scoped x86 source approval: no consequential blocker found in the current browser activation or its main wiring. This is not linked-image approval or browser guest acceptance.** The inspected strict link is red; resolve and audit that result before first QEMU. No tests, builds, VM, agents, commits or implementation edits were performed. Only this audit was written; source reads, hashes, token counting and a read-only Spark2 log inspection were used.

## Scope and dependencies

Reviewed actual `kernel/src/browser_guest.rs`, Browser-specific `main.rs` wiring, ADR0077, the nearest working `cxx_guest.rs` startup, and the called scheduler, TLS, runtime, thread registration, owner/service and resource interfaces. Existing VM, queue/returning-quit and service audits remain scoped dependencies, not repeated full reviews. The separate `2026-10-27-browser-thread-source-r3.md` is now present and closes the R2 P1 in the scheduler ownership-staging correction. This activation approval depends on that reviewed scheduler revision; it does not approve a rollback to by-value capture destruction under Core/Enter.

## Startup, admission and ownership

The Browser feature includes Cxx prerequisites but excludes the small `cxx_guest` module and its entry branch. Capture selects `browser_guest` and uses the authentic executable before boot mappings retire. The standalone network probe is excluded for Browser. `main.rs:575–599` passes the verified launch's HTTPS configuration/resource token, actual endpoint and entropy-seeded route, and takes the sole fresh `namespace.network` owner exactly once. Physical-page policy sums checked, page-aligned classified RAM entries, excluding MMIO/framebuffer holes; it is neither free-frame count nor invented host memory.

`browser_guest.rs:335–360` follows the accepted relocation/TLS setup: permanent Host/Frames and Prepared, genuine once-only IFUNC resolution before constructors, genuine linked TCB descriptor/helper, scheduler identity, and a 1,024-page (4 MiB) guarded RW/NX owned stack. Scheduler pin extraction moves no allocation and immediately leaks its owner. Initial TLS and mapping owners are immortal. Entropy/InitialThread validation remains the genuine TLS path. Initial mapping uses the existing boot mapping path; the boot stack is not advertised as an owned `StackInfo`.

The initial entry is `Task::foreign`, not an abandonable Rust closure. Scheduler startup passes a raw context pointer after releasing Core/Slot/Task borrows. `enter` takes `Boot` out of `Option`, leaving `None`, and `setup` consumes its owned inputs before any constructor or browser entry. All backend/runtime/owner allocations, temporary archive vectors and moved network/resources are handled under the native heap mask. `Started` contains only immortal references/slices; no startup guard, owned temporary or mutable context borrow survives into foreign execution.

`mapping_stack` rejects the dispatcher, authenticates initial ThreadId plus hardware FS against the retained TLS owner, and otherwise asks the thread backend for authenticated child bounds. VM admission reads real RSP, requires containment, at least 1 MiB usable size and at least 768 KiB remaining below RSP. The thread adapter receives this same ownership hook and applies its own admission check. This is conservative admission policy, not measured worst-case stack proof. A mismatched initial FS cannot gain admission through the registry fallback because `current_stack` validates that FS again.

Initial registration is completed on the real native initial stack before any foreign call: native task identity/foreign flag, Runtime TCB, thread initial stack/TLS record, child pointer and thread export activation (`:264–274`). The older registration comments say “before execution/starts”; the actual safe handoff here is before foreign execution/export access, with native setup already running. Inspection found no dispatch, constructor or foreign callback in that publication interval and no reliance on the missing initial record before it is installed. No invented dispatcher authority is required.

The authenticated resource token returns image-owned read-only bytes. Setup uses the shared filesystem archive parser (96 members, 2 MiB/file) and atomic read-only import, drops descriptors/paths under the mask, then publishes the backend. It does not retain bootloader module addresses or a duplicate permissive parser. Runtime policy/capacities are explicit and finite.

## Foreign calls and real services

The genuine initial TLS publication helper runs with the actual installed FS before `Runtime::initialize`. Runtime lifecycle state access releases its exclusive guard before invoking preinit/init callbacks. Libc/thread exports and the immortal BrowserOwner/OwnerRuntime are installed before constructors can enqueue work. There is no active setup mask or mutable service borrow across constructors, entry or pump.

The owner receives the real Network and NativeNet, authenticated root, Host-relative wall clock anchored in boot time, hardware entropy through the TLS runtime, actual Desktop/window/output Frame and authentic external response functions. The 960×668 viewport matches the body of the 960×704 window. Presentation uses the existing copy/render/Host presentation path and releases the C++ frame after state/mask release. Activation introduces no substitute response or pixel generator. The current URI is exactly `https://aluminos.test/browser` (`:305`); ADR0077's `/aluminos` sentence is stale documentation, not the executed URI.

The prior service/queue contracts still apply: C++ callbacks are nonthrowing, ordinary quit returns, service mutations release their borrows/masks before foreign delivery, and component-terminal abandonment is whole-component quarantine. An active capture or C++ frame can remain unretired on terminal Exit only because its stack, backing, callback dependencies and entire component are retained forever. This is not graceful cleanup or permission to restart. No newly introduced Rust owning temporary or exclusive borrow is abandoned outside that explicit contract.

## Dispatcher and terminal behavior

The owner reaps children on its authentic mapped stack, calls the real pump one dispatch at a time and yields between calls. Waiting uses the owner's actual WaitToken and scheduler deadlines; the boot dispatcher drives Host dispatch and bounded 50 μs stalls.

`terminate_component` publishes status/terminal then exits the actual foreign task without retaining a registry borrow or mask. `scheduler.run(1)` returns after that one switch; its bookkeeping may mark/wake slots but cannot execute a second component task. The terminal branch is checked before join, Host dispatch or another run. It performs console-only diagnostics and halts, retaining all owners/contexts/children. `context_ok` denies subsequent component admission. Fatal diagnostics likewise avoid Host and scheduling, including poisoned-Host failure.

Unexpected initial ThreadExit is detected by genuine `try_join` before another task dispatch. Its retained stack/TLS wrappers do not unmap; the scheduler drops metadata under its own allocation mask, outside Core. Entry's Boot is already None. Child reap is never attempted on the dispatcher. Neither unexpected exit nor navigation submission emits a browser pass. No fini, component teardown, unload or restart is claimed.

## Evidence boundaries and remaining gates

Read `/tmp/aluminos-browser-wiring/browser-link.log` on Spark2 without running anything. The saved strict `--no-undefined --gc-sections` link failed with unresolved `__start___lcxx_override` and `__stop___lcxx_override`, referenced by libc++abi's `stdlib_new_delete.cpp.o`. That is a concrete linked-image blocker, not evidence of a successful 76-archive kernel closure. The log suggests section-retention handling; this audit does not prescribe or approve an unreviewed linker fix. A later parent run may supersede the inspected log.

The current build script removes only its owned OUT_DIR `browser-resources.tar` before copying the frozen read-only input. The reported red/green regression is parent-owned evidence, not rerun here. Saved activation object/export evidence predates the scheduler correction and current URI; it supports the prior compilation snapshot, not an exact final image claim.

Source-policy wiring remains a parent gate. Image-harness browser acceptance remains explicitly unavailable. Host TLS/document-preview evidence under `tests/browser-page` is separate host-only evidence; neither that fixture nor this review proves native HTTPS, page execution or rendered output. No current engine IME binding is established. These limits do not invalidate a diagnostic first QEMU once link/policy prerequisites are satisfied, but they prohibit calling that run browser acceptance without a genuine verifier.

## Exact unsafe ceilings and snapshot

Counted only with the repository `scripts/arch-check.py` comment/string masker, without running its checks. Macro tokens count at definition, not expansion. No reserve is approved.

| File | Exact ceiling | Activation delta |
| --- | ---: | ---: |
| `kernel/src/browser_guest.rs` | 40 | New module |
| `kernel/src/main.rs` | 33 | +1 from existing ceiling 32: Browser `run` call at line 595 |

Browser tokens occur at lines 20, 60, 75, 120, 127, 129, 163, 169, 175, 181, 185, 186, 188, 189, 196, 224, 225, 235, 239, 246, 253, 264, 265, 266, 272, 281, 291, 294, 297, 300, 301, 303, 306, 313, 329, 342, 343, 344, 350, 357. Existing dependency ceilings remain owned by their audits.

SHA256 at inspection:

```text
964b02cf47a19c053e3acc282e8f27261b63df60493ee0fd3fb8b98fea0164e5  kernel/src/browser_guest.rs
b93a85541743e4b30cbaa83f36361d45477b9c069de8da7dfab973c16d97d59e  kernel/src/main.rs
d4920db97f42869cfeb760d85eab6395d8f66791d169856ca406ebd80647dcdb  kernel/src/personality_threads.rs
fdad6f60d4e195bf9ceedaad85387b61a08d9acdba4dd770eefff4af8758f132  kernel/scheduler/src/lib.rs
e2547fe35b3f10826880366a5965c34a217642bbfa79c2bda542487fec16c586  kernel/build.rs
cb39f798de02aedadec5ba8b7d3889a32f93b384defaf40709ae4cd4279d6a2f  kernel/src/browser_owner.rs
f4b83ee492f47bc5344f10a274c3680408b9f692aa11e4236464a3ebedf50450  kernel/src/browser_services.rs
```
