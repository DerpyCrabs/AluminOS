# Input interrupt wakeup

The native browser now uses its existing executor epoch/wait registration for
input notification when both devices have authenticated MSI-X routes. Polling
profiles retain the 10 ms service deadline. This is a functional wakeup change,
not a shorter benchmark polling interval. It does not turn the measured DOM
response-marker flush into a physical photon endpoint.

## Ownership and routing

The closest working path was NativeNet::prepare_irq and the network service's
ServiceIrq observation. The retained ARM controller now admits additional
requesters without creating another ITS or redistributor owner:

- BootstrapHost authenticates each device's own ItsSource against the retained
  ITS mapping before issuing a private receipt to Runtime/Prepared.
- Each fresh DeviceID gets a disjoint, zeroed, 256-byte-aligned ITT slot. Bounds
  derive from GITS_TYPER, configured BASER coverage, available ITT storage and
  LPI capacity. Duplicate/live remapping and exhausted capacity are rejected;
  reserved slots are never reused after a failed hardware transaction.
- Each requester has independent events, LPIs and property invalidations. The
  original network binding remains intact. Each destination CPU accepts a
  bounded set of installed bindings and counts each one separately in its IRQ
  entry. No driver, owner callback or scheduler runs in the interrupt handler.
- Input uses the driver's existing masked MSI-X assignment/readback transaction.
  Failed activation quarantines queues. Configuration generation remains checked
  under MSI-X; the driver does not read the legacy ISR in this mode.

The MAPD constraints follow Arm IHI0069H.b §5.3:
https://documentation-service.arm.com/static/67eaa4d098aa3c3b6eea7351

## Wait and shutdown protocol

The CPU 2 dispatcher observes network, keyboard and pointer counters separately.
It captures all observations before servicing them and rechecks the entire set
under its authentic mask before WFI. Input service snapshots its new counter
before checking the old one, so an intervening interrupt remains visible on the
next pass. A changed counter calls the existing executor notify_source, which
advances the epoch and wakes the owner's WaitDomain registration.

Before parking, the owner arms both queues on each input device and rechecks
completion indexes without consuming events. Already-completed input returns to
poll immediately. Pending browser commands suppress notifications until they
drain; only BUSY retries retain the 1 ms delay. The one-outstanding-delivery guard
still spans run and destroy. Fresh commands use the ordinary ready queue.

A private notifier lock spans only the short Rust executor notification; no
foreign callback or driver queue access occurs under it. Shutdown and terminal
publication detach the notifier under the same lock. Once detach returns, no
late input IRQ can call the terminated owner's executor. Device/controller
owners remain retained.

## Verification

- 14 input-driver tests, 13 network-driver tests and 12 browser-input routing
  tests passed for the driver/retry prerequisites.
- Five ARM interrupt/accounting tests passed, including distinct ITT/event/LPI
  ownership and capacity failures.
- Platform tests passed: changing any of eight independent observed counters
  invalidates the idle predicate; duplicate replacement and overflow are denied.
- Native `input-irq-pilot` completed five textarea keys and five wheel scrolls,
  with all ten marker samples accepted. Serial evidence independently records
  network LPI 8192, keyboard LPI 8194 and pointer LPI 8196 delivered on CPU 2.
  The rendered frame was inspected: five typed characters, five scroll events,
  and a 120 px final scroll offset. This run has no periodic input sleep cap.
- Architecture source policy and diff whitespace checks passed. These checks
  are not an independent architecture audit or a hardware race proof.

The pinned 200+200 remeasurement (`latency-native4-irq`) accepted every event;
key p50/p99 is 113.524/121.980 ms and wheel is 14.681/22.505 ms.
Its independently replayed results and inspected final frame are in RESULTS.md.
The previous `latency-native4-ready` comparison predates this wakeup integration.
No I12 parity or general latency advantage is established by the pilot.
