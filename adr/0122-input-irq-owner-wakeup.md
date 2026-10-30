# ADR 0122: Input interrupts wake the retained browser owner

Status: Proposed — implemented and exercised by the native pilot; independent
architecture review and complete Goal 3 acceptance remain pending.

## Context

The browser owner's 10 ms service-poll deadline adds avoidable input delay.
ADR 0118 already gives the network service an authenticated ITS route and a
read-only interrupt observation. That route cannot represent unrelated input
requesters, and a second ITS owner would violate controller ownership. Browser
callbacks and input queues must remain on their existing owner; IRQ entry must
not invoke foreign code or acquire component locks.

## Decision

Extend the retained ITS/RD owner with bounded independent requester slots.
BootstrapHost authenticates each ItsSource against the existing ITS claim and
passes a sealed receipt to Runtime/Prepared. MAPD uses a fresh zeroed ITT extent
for each DeviceID; bounds derive from hardware entry size, configured device
coverage, allocated ITT memory and the LPI range. Slots are never remapped or
reused, including after failure. Each binding has a distinct per-source event
and LPI, with property invalidation addressed to its true owning requester.

The destination admits at most eight installed service bindings. The existing
exception handler only acknowledges, increments the matched local/global
counter, and returns. A read-only IrqObservations set lets dispatcher idle
recheck every relevant route under its authentic mask. Neither the set nor a
ServiceIrq receipt grants device, routing or memory authority.

Input queue access remains on the browser owner. The CPU 2 dispatcher forwards
changed keyboard/pointer counters through the existing executor notify_source;
there is no new thread or worker queue. The owner arms and rechecks both input
queues before waiting, and WaitDomain arbitrates notification against wait
registration. When both input routes are installed, the executor's true deadline
replaces the periodic input service deadline. Polling profiles keep their
existing bound. Backpressure suppresses notifications; BUSY callback retries
retain their 1 ms delay and one-outstanding-delivery exclusion.

Notifier detach serializes with short Rust-only notification before shutdown or
terminal-context publication. No owner reference escapes the notifier lock.
A late interrupt can still increment its permanent counter but cannot enter a
terminated executor. Controller, mappings and queue owners remain retained on
failure and shutdown; this change introduces no reclaim/reset path.

## Trade-offs and limits

Input delivery still crosses from the admitted service CPU to the existing
browser owner via its native wait token. Sharing the existing retained collection
avoids a second redistributor owner; routing directly to CPU 0 would need a
separate authentic collection/IRQ-consumer design. Fixed limits fail closed
instead of reallocating live hardware tables. This change is ARM native SMP
integration; x86 and non-SMP polling profiles do not claim event-driven input.

Two unsafe call sites were added at the architecture boundary: installing a
fresh authenticated requester in the retained controller, and the controller's
MAPD/MSI allocation operation. Their safety contracts require the sealed source,
existing owner, bootstrap mask, zeroed disjoint ITT slot and installation before
unmask. Numeric slot bookkeeping and observation aggregation contain no unsafe
code. Existing AP assembly now scans only its fixed installed-binding array.

## Evidence

See `tests/input-latency/WAKEUP.md` and
`tests/virtio-gpu/evidence/input-irq-pilot/`. Host tests cover ITT/event/LPI bounds,
independent observations, MSI-X activation failure, arm/recheck and BUSY retry
behavior. The guest pilot records independent network/keyboard/pointer delivery
on CPU 2 and ten accepted real input/marker trials. These checks do not replace
an independent I1–I12 audit or prove all hardware interleavings. Comparative
latency belongs in the measured results, not this design decision.
