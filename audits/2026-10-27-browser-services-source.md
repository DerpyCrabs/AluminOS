# Native browser services — independent source review, 2026-10-27

**Disposition: scoped source approval; no concrete blocker found in the frozen binding implementation. Not parent integration or native browser runtime acceptance.**

Reviewed `personality/browser-services`, `kernel/src/browser_services.rs`, `kernel/src/browser_owner.rs`, `tests/browser-services`, ADR0074, the actual C++ service consumers/header and relevant native scheduler/Host/desktop interfaces. The queue returning-quit review (`2026-10-27-browser-quit-source-r2.md`) and HTTP owner review (`2026-10-27-http-request-owner-source.md`) remain scoped dependency approvals, with their stated limitations. This review does not reopen unrelated hardening or independently approve their entire implementations.

Only this audit was written. Inspection used source reads, saved logs and read-only hashes, including the existing Spark2 C++ trees. No builds, tests, policy-check runs, VMs, agents, commits or implementation edits were performed. Scope is x86 only.

## C ABI and request ownership

`personality/browser-services/src/lib.rs:9–49,218–230,280–283` matches `personality/libc/browser/include/aluminos/browser-v1.h:12–13,36–76`: C representation, field order, pointer/size types, by-value Frame and Bytes, u64 identities, u32 status/error values and C callback conventions. On x86_64 the descriptors are Bytes 16, Header 32, Request 80 (cache mode offset 72), Frame 56 (release offset 48). The Rust and freestanding C fixtures assert these sizes/offsets. The three generated service exports have the matching signatures; no callback address is fabricated by this layer.

The actual Spark2 toolchain native header at `/home/crab/Projects/AluminOS-cxx-entry/native-source/ladybird/Libraries/AluminOSBrowser/include/aluminos/browser-v1.h` was read directly. Its hash is `5a6a41458eb88dea0e7c854efabc897fcf3b25e4e26f7deabf410fc5fab2d717`, the intentionally preserved pre-quit input in `toolchains/cxx/browser-quit/sources.lock.json`. Its service declarations match. The applied build overlay at `/home/crab/Projects/AluminOS-cxx-entry/build/x86_64-browser-quit/source/Libraries/AluminOSBrowser/include/aluminos/browser-v1.h` hashes to `77a0b4c2cba322614aea89d69daaa2720397b4a4e84a5e8da72b392fe32725a3`, matching the shared header and saved binding provenance. The returning-quit layer changes the queue contract/query, not these service layouts or signatures; the preserved base tree is not evidence of a service ABI mismatch.

`copy_request` (`lib.rs:92–129`) copies all retained fields before return, bounds foreign ranges/header counts/body bytes, restricts the URI to the finite HTTPS authority and reuses HTTP encoding policy. `origin_path` (`:59–78`) rejects authority suffixes, credentials, explicit ports and alternate schemes, strips fragments and handles empty/query-only paths. Cache-only mode fails; other admitted modes perform a fresh request. Raw pointer validity/alignment and immutable lifetime remain explicit unsafe caller obligations, not properties proven by bounds checks.

`kernel/src/browser_services.rs:61–95` consumes monotonically admitted C++ IDs, including rejected starts, and maps successful starts to the real Manager RequestId. It does not invoke a foreign completion. C++ `Requests/RequestClient.cpp:20–31,43–51` defers starts and handles a rejected start after the native call returns. Skipped IDs are legitimate; `IdMap` (`lib.rs:250–276`) neither assumes contiguous numbering nor reuses identities.

Manager events become separately owned captures in original order (`browser_services.rs:97–130`). Headers retain both owning field buffers and descriptors into those stable buffers (`lib.rs:287–318`); body bytes are owned. Terminal translation removes the ID mapping before queue delivery. `browser_owner.rs:146–162` preserves order while transferring tasks after the service borrow ends. `Delivery::run` (`browser_services.rs:187–191`) only borrows the capture, asserts the engine owner and calls the authentic C++ callbacks outside service state/masks. The accepted runtime retains an active capture across nested dispatch.

Cancellation (`browser_services.rs:140–149`) calls the real Manager cancellation and transfers its sole terminal event; repeated cancellation after removal is a no-op. Shutdown (`:151–157`) stops admission and cancels remaining sessions. Earlier queued payloads remain owned and valid. C++ removes an ID before native cancellation (`RequestClient.cpp:35–40,54–59`), and all response exports ignore absent IDs (`:66–85`). Thus late headers/body/terminal callbacks do not revive a cancelled RequestClient. The binding inherits the reviewed queue quit rule: discard captures without delivering completions. Parent must shut down sessions and arrange final retirement; quit alone is not HTTP shutdown.

## Real owner, masks and retained resources

The nearest native patterns are `kernel/src/thread_runtime.rs:9–24` (ClockIrq backed by BootstrapHost) and `kernel/src/personality_threads.rs:22–24` (saved-state Host mask). This binding uses the same actual resource types and prior-mask restoration, not a test Host or polling scheduler.

`browser_owner.rs:50–98` requires construction on the registered running engine task, checks context/current identity, allocates a genuine `WaitToken::new`, and retains Host/Scheduler/ThreadId. `kernel/scheduler/src/lib.rs:333–337` also returns a dispatcher identity outside a task, so the unsafe constructor's explicit **never dispatcher** obligation matters; equality alone is not task registration proof. The constructor and one-time activation contract (`browser_owner.rs:125–135`) require authentic resources, immutable immortal ownership, the exact runtime-owner pairing and exclusion of producers until all slots are installed. `unsafe impl Sync` (`:45–48`) is valid only under the disclosed sole-CPU cooperative contract, not SMP.

`state` (`:137–142`) checks owner, acquires the real Host mask and releases its RefCell borrow before restoring interrupts. Request copies, Manager operations, event/capture allocation, pixel allocation and replaced-image destruction occur there. Task-vector destruction is explicitly masked (`:161–162`). Capture destruction asserts owner and masks only its internal Rust deallocation (`browser_services.rs:193–199`); no C++ destructor is called within that mask.

`NativeServices::poll` (`browser_owner.rs:187–189`) drives Manager with the actual NativeNet and Host time. `wait` (`:191–199`) calls the real Scheduler Thread::wait with the owned token and atomic epoch comparison, with no service borrow/mask held. Scheduler `:507–540` compares and publishes Waiting under IRQ exclusion before context switch; `notify` (`browser_owner.rs:201–203`) wakes that same token. The helper (`lib.rs:350–354`) caps the absolute deadline at now + 10 ms, including an empty queue, so polling-only NIC input has a finite revisit. This is a scheduler park/deadline path, not fake sleep or a busy polling wait. Actual timer dispatch and Scheduler::run/idle driving remain parent obligations.

`Inputs`/`State` (`browser_services.rs:13–59`) move and retain the real Manager-owned Network, NativeNet, roots, route, Desktop/window and output Frame; time/entropy owners have static lifetimes. The exact route is checked (`browser_owner.rs:74–82`); authentication of endpoint, roots, entropy and live time is explicitly delegated to parent. No ownership claim follows merely from providing a correctly typed but unauthenticated resource.

## Presentation and release

The real C++ producer clones its bitmap and transfers an owning reference/release function (`personality/libc/browser/NativeView.cpp:66–85`). `copy_image` (`lib.rs:134–170`) checks explicit format/alpha enums, geometry, stride and snapshot limits, swizzles visible BGRA to owned RGBA, ignores padding and uses Frame::freeze to reject invalid premultiplication. It retains no foreign pixel pointer.

`browser_services.rs:159–168` checks view/shutdown, transfers the image to actual Desktop::set_content and renders the retained scene. `ui/desktop/src/lib.rs:113–118,150–152` preserves the existing window body policy and uses CpuRenderer. `browser_owner.rs:230–237` calls real Host::present_frame, whose implementation is `kernel/src/acpi_host.rs:608–614`.

`consume_frame` (`lib.rs:344–348`) invokes release exactly once after the processor returns, so successful presentation, wrong view, stopped service, malformed image and Host presentation rejection all release after the RefCell borrow and IRQ mask have ended. Missing release is fatal before processing (`browser_owner.rs:225–227`). Fatal termination/unwinding is not a normal rejection path and has no graceful-release guarantee. The void ABI reports no display success; this source path is not rendered evidence.

## Saved verification and remaining acceptance boundary

All three `evidence/source.sha256` entries and all 18 hash entries in `evidence/provenance.txt` match current local files. The latter covers the binding, selected dependencies, shared ABI/RequestClient, tests, scripts and standalone lockfile; it is not a hash manifest of every transitive kernel input.

Saved `green.log` records eight passing host unit tests. All five semantic mutation logs reach an assertion failure (swizzle, identity admission, terminal mapping removal, release and wait cap), rather than merely failing to compile. The identity mutation fails first at zero-ID admission; it does not independently demonstrate every reuse assertion. `x86-compile.log` records successful production x86_64-unknown-none compilation; `x86-symbols.log` contains the ten queue/service symbols and constructor wrapper. The fixture takes actual native types and is never invoked. The empty successful C compiler log is consistent with the checked subprocess sequence in `verify-spark.py:30–32`; no new C compilation was run here.

The tests exercise pure helpers and Queue<Completion>, not the concrete BrowserOwner, actual IRQ masking, native cancellation transport or C++ rendering. Those properties above were inspected in source. The disposable compile fixture supplies dependencies/modules and Host presentation capability; current parent activation is not implemented. ADR0074 accurately leaves authenticated hooks, native task/TLS/VM setup, activation, timer/scheduler driving, shutdown/final retirement and real Ladybird HTTPS/rendering to parent integration and guest acceptance. No additional source blocker is inferred merely from that explicitly pending work.

## Exact unsafe-token ceilings

Counted with only the existing `scripts/arch-check.py` comment/string masking function, extracted without running policy checks. Counts include unsafe function-pointer types, declarations, traits/impls, blocks and attributes; macros count at definition, not again at expansion. Exact ceilings have no reserve.

| File | Ceiling | Token line numbers |
| --- | ---: | --- |
| `personality/browser-services/src/lib.rs` | 30 | 48, 80, 87, 92, 100, 101, 102, 106, 111, 112, 134, 152, 176, 177, 179, 211, 218, 219, 222, 224, 228, 229, 230, 281, 282, 283, 322, 323, 344, 347 |
| `kernel/src/browser_services.rs` | 10 | 61, 70, 159, 163, 187, 188, 191, 193, 194, 197 |
| `kernel/src/browser_owner.rs` | 10 | 48, 59, 130, 159, 171, 209, 210, 216, 222, 230 |
| `tests/browser-services/src/lib.rs` | 17 | 46, 49, 51, 53, 66, 70, 76, 86, 88, 89, 92, 96, 99, 126, 172, 173, 195 |
| **Total** | **67** | **50 production + 17 tests** |

No entries for these files currently exist in `unsafe_budget.toml`; this audit supplies exact reviewed ceilings for parent policy wiring and does not edit that file. Existing queue ceilings remain in its separate review. Generated compile-fixture tokens are outside these production/test source ceilings.
