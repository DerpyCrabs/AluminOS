# ADR0074: Concrete native browser service and owner bindings

Status: implemented, finite source/unit/x86 compile verification; parent activation,
independent binding review and native Ladybird guest acceptance pending.

## Decision

`personality/browser-services` is an isolated `no_std` crate with the exact three
service import descriptors/exports from `browser-v1.h`. It copies bounded request
inputs, validates the finite URI, translates BGRA premultiplied snapshots to owned
RGBA Images, and owns completion payloads. It contains no POSIX backend.

`kernel/src/browser_services.rs` owns the real HTTP Manager (which owns Network),
real NativeNet, authenticated TLS/time inputs, request identity map and existing
Desktop/window/output Frame. `kernel/src/browser_owner.rs` implements the accepted
browser-runtime NativeServices with BootstrapHost, NativeScheduler, the actual
registered engine ThreadId and a newly allocated authentic WaitToken. It emits
both the queue exports and the three concrete service exports. No module is yet
activated by main, and no existing activation path or C++ adapter was changed.

The conditional HTTP source review is
`audits/2026-10-27-http-request-owner-source.md`. Its recovered command excerpts
are not full contemporaneous logs. This binding does not broaden that acceptance.

## Finite network authority and lifecycle

Parent authenticates the route `https://aluminos.test/` to `10.0.2.2:8443`, HTTP
Host `aluminos.test`, TLS name `aluminos.test`, roots, live TimeSource and actual
EntropyRuntime. Constructor enforces those exact route fields; it does not invent
DNS, roots, entropy or time. URI admission rejects other schemes, authority
suffixes, credentials and explicit ports. It strips fragments and supplies `/`
for an empty path or query-only URL. Existing HTTP policy validates method, path,
framing and header bytes. Requests copy at most 128 headers/16 KiB of header
fields, 8192 URI bytes and the HTTP body's 8 MiB bound. Cache mode 5 (cache-only)
is rejected; 0–4 use a fresh network request, with no invented cache hit.

C++ IDs start at 1 and can have gaps because deferred starts may be cancelled.
IDs are consumed monotonically, including rejected starts, and mapped to the
Manager's independent RequestId. HTTP events are converted into separately owned
queue captures, preserving headers/body/terminal order. Start never runs a C++
completion inline. Native cancellation releases the actual connection and TLS
state through Manager::cancel, queues its terminal event and removes the mapping.
Previously queued payloads remain valid; the existing C++ adapter has already
removed the ID and ignores all late events. No capture refers to a RequestClient.
Shutdown releases all Manager sessions and queues cancellation events once.

Payload construction, allocation, destruction, state mutation and HTTP operations
use the real Host IRQ mask. Queue handoff follows release of the service borrow.
Foreign run callbacks borrow only the capture's own stable bytes. Foreign run,
release and destroy entry points execute only on the engine owner. Internal Rust
capture destruction reacquires the allocation mask after entering its destroy
callback; no foreign callback is invoked inside that mask. Queue quit discards
payloads without calling C++ completions, per the accepted runtime contract.

## Presentation

The actual Desktop API is `set_content`, not `set_image`. One parent-assigned
view_id maps to an existing WindowId; the binding moves the actual Desktop into
its service state. It preserves the window frame/title/clip/policy, sets the
owned Image on its body, invokes Desktop::render (CpuRenderer) and calls
BootstrapHost::present_frame. There is no ImageGen or screenshot substitute.

Frame admission checks the explicit BGRA8888/premultiplied enums, nonzero geometry,
8192-per-axis bound, stride arithmetic and a 32 MiB input snapshot bound. It copies
visible channels to packed RGBA and uses Frame::freeze to reject RGB > alpha.
Padding is not interpreted. The authentic release callback runs exactly once
following the processor, including wrong view, malformed pixels, shutdown and
Host presentation rejection, with no IRQ mask or state borrow. A missing release
callback is an ABI invariant violation and terminates through native fatal.
The void ABI has no presentation-success report. An unavailable display does not
become a successful presentation. Native rendered evidence remains a guest gate.

## Parent installation hooks (not yet applied)

1. Add dependencies on `aluminos-browser-services`, `aluminos-browser-runtime`,
   `aluminos-http`, and no-default-feature `rustls = =0.23.46` (typed certificate
   error classification); enable existing scheduler/network/TLS dependencies.
   Exclude the three isolated workspaces from the root workspace as in the compile
   fixture. Add only the two new modules to the parent browser feature. Its real
   Host presentation capability must be enabled. Do not combine existing smoke
   image feature flags: they deliberately reject that combination.
2. On the actual registered running engine task, under native allocation discipline,
   call unsafe BrowserOwner::new with authentic Host, NativeScheduler, Thread::id,
   Hooks and Inputs. Context hook must prove the actual sole foreground CPU,
   outside IRQ and panic; fatal must terminate without unwind. A constant-true
   context hook is not acceptable. Callback addresses come from the loaded C++
   image's actual response exports. Foreign pointers must be live authentic
   immutable readable ranges; the descriptor validator is not a VM probe.
3. Retain/leak the owner immutably. Construct and retain OwnerRuntime::new(owner).
   Call unsafe owner.activate(runtime) once with this exact runtime-owner pair.
   This installs the self identity, runtime and both ABI export slots. No producers
   or ABI calls may enter until the complete installation returns. No replacement,
   mutable late wiring, unregister or concurrent activation is supported.
4. Dispatcher must drive actual Host timer dispatch and Scheduler::run/idle
   deadlines. NativeServices::wait invokes Scheduler's Thread::wait with the real
   WaitToken and atomic epoch comparison, with no service borrows held. The
   deadline is min(queue deadline, now + 10 ms), including when the queue has no
   deadline, so polling-only NIC reception cannot stall indefinitely. Notify uses
   Scheduler::wake. No fake sleep, busy poll wait or fabricated thread ID exists.
5. Before component quit, stop producers and invoke owner.shutdown. Complete C++
   lifecycle cleanup and drain queued captures on owner as required by the
   accepted returning-quit runtime; perform its final post-producer pump before
   releasing callback dependencies. Owner/Host/scheduler/device remain immortal.

The unsafe Sync contract is explicitly single-CPU cooperative execution, not SMP
synchronization. Authentication, stack/TLS setup and VM admission remain with
parent and the designated thread/VM implementers. No foreign ABI may unwind or
abandon a Rust service frame; callbacks may use the runtime's nested pump, whose
capture accounting keeps the active payload alive.

## Verification and limits

See `tests/browser-services/README.md` and retained evidence. The Spark fixture
compiles actual native modules plus their actual exported functions for
x86_64-unknown-none, taking genuine resource types as constructor arguments; it
never fabricates a device/Host/thread or runs that constructor. Pure tests cover
ABI layouts, URI identity, bounded copies, pixel ownership/premultiplication,
ID translation, queued completion order, release on rejection, and finite idle
poll deadlines. Semantic mutation reds establish that these assertions fail when
swizzle, ID reuse/removal, release, or the finite polling deadline is broken.

This does not prove native NIC delivery, scheduler wake behavior in a guest,
C++ callback/TLS authenticity, rendered Ladybird HTTPS, or browser runtime
acceptance. Those require parent activation and the real guest, after review.
