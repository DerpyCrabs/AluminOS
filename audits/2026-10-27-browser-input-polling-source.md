# Native browser input polling source review — 2026-10-27

**Disposition: source approved for the narrow queued-polling correction. No consequential ownership, lifetime, reentry, quit or stack blocker found in this delta. Owner unsafe ceiling is exactly 14; policy registration still says 11. This is not runtime acceptance.**

Read-only inspection of shared source, prior [rejection review](2026-10-27-browser-native-input-source-r2.md), retained diagnostic evidence and Spark2 `/tmp/aluminos-browser-input-queued-01`. No builds, tests, QEMU, ARM work, agents or commits were performed. Only this audit was written. The parent still owns the focused actual x86 guest and evidence registration.

## Polling and delivery

The previous outer-loop `service_input` depended on the blocking C++ pump returning. `Runtime::dispatch_one` instead repeatedly calls `NativeServices::poll` while waiting for work. Adding `poll_input` there services input on the existing native polling path, alongside network work, without synchronously dispatching from a poll hook. The outer guest loop now only refreshes the overlay after its pump returns.

`poll_input` authenticates the owner, masks IRQs and exclusively borrows NativeSeat. It polls the actual retained devices only when pending commands are empty, copies reports into owned batches, routes them and renders/presents native desktop state. Nested State masking restores the already-masked state. Batches and their allocations are dropped before the outer mask ends. This is the established owned-device/render path, not synthetic frontend input. No foreign frontend call occurs in collection or routing.

The reservation is made while NativeSeat is borrowed. That borrow and its IRQ mask end before `enqueue_after(1, task)` adopts the capture. The capture points to the exact activated immortal BrowserOwner, not a temporary command or queue element. No heap allocation or owner reclamation is attached to this capture. The three added unsafe sites are queue adoption and the two callback pointer dereferences; their lifetimes and owner-only execution are supported by the actual Runtime contract.

`deliver_input` authenticates through `service_input`, copies one scalar front command under a short mask, then calls the genuine foreign dispatcher with all NativeSeat/State borrows and masks released. The reservation remains held throughout the call and overlay refresh. Nested native polls can neither reserve a second delivery nor pop the active command. While that front command remains queued they also cannot poll more devices. If the queue becomes empty after consumption, later polling may collect new commands, but cannot deliver them until retirement. No new input-driven recursive dispatch chain was found.

`Runtime::retire` invokes destroy after run returns, outside its own queue borrow/mask. `retire_input` authenticates the owner and clears the reservation under a fresh mask; duplicate retirement is terminal. The immutable owner reference is never treated as uniquely owned storage or freed. Queue/adoption exhaustion remains terminal under the existing Runtime contract; there is no recoverable failed-adoption path that silently strands a reservation.

Ordinary-rejection semantics remain intact: statuses 1/4/13 consume exactly one command and log rejection; they neither terminate nor use legacy fallback. Completed also consumes once; BUSY retains the front command; unexpected failures remain fatal. Legacy fallback remains limited to 10/11/14. Overlay synchronization and its owned snapshot release remain outside foreign-call-spanning native borrows/masks. Round 2's P1 stays closed.

## Quit, scheduling and finite limits

Runtime quit is checked before polling and after poll. Pending captures are drained without run only when dispatch depth reaches zero; active callbacks first return and destroy normally. Thus quit retires a queued input reservation without entering a released frontend, and nested quit does not destroy an active capture underneath its callback. Retirement does not enqueue replacement work or invoke C++. No new shutdown producer or dependency release is introduced. Pending scalar commands can remain in the immortal owner after quit without a dangling frontend reference.

The one-millisecond due time applies to each newly reserved delivery, including BUSY retry after retirement. It prevents repeated immediate delivery inside one native poll and allows other queued work to run. It is a millisecond-clock scheduling delay, **not** a maximum latency, retry-count limit or eventual-success proof. Permanently BUSY can still retain the front command indefinitely. Idle native waiting remains capped by the existing 10 ms service deadline. At most one input capture is outstanding within the shared 1024-capture runtime limit, including active captures. The two-device/256-events-per-device polling bounds and 1024-command routing check remain unchanged; no new loss-recovery or global cross-device chronology guarantee is inferred.

## Stack inspection

Inspected disassembly of the saved actual `queued-kernel.elf` (ELF64 x86-64), without building it. Explicit stack reservations, excluding pushed registers/return addresses:

| Function | Reservation |
| --- | ---: |
| Runtime `dispatch_one` | `0xe98` (3736 bytes) |
| Owner `deliver_input` | `0x58` (88 bytes) |
| Owner `retire_input` | `0x18` (24 bytes) |
| Guest `enter` | `0x1bf8` (7160 bytes) |
| Guest `setup` | `0xa92e8` (692968 bytes) |

The saved linked code has no standalone poll_input/service_input symbols; their source paths are inlined. The scalar capture adds no stack-resident owner, report array or runtime queue. Setup still returns before the permanent pump; its large frame is not live during input delivery. Enter plus setup reserve 700128 bytes on the existing guarded 4 MiB task stack. Delivery now runs within the runtime dispatch stack, whose reservation is included above, and the reservation guard prevents input from recursively delivering itself. Existing foreign nesting and VM remaining-stack admission still apply. These observations are not a whole-program stack bound or runtime high-water measurement; the earlier boot/Host accounting is not re-certified by this narrow review.

## Exact unsafe ceilings

Independently counted `unsafe` tokens after applying only `scripts/arch-check.py::code_only`, extracted without executing the policy scanner:

| Source | Count / justified ceiling |
| --- | ---: |
| `kernel/src/browser_input.rs` | 5 |
| `kernel/src/browser_owner.rs` | **14**, previously 11 |
| `kernel/src/browser_services.rs` | 10 |
| `kernel/src/browser_guest.rs` | 39 |
| `kernel/src/main.rs` | 33 |
| `personality/browser-interaction/src/lib.rs` | 21 |
| `tests/browser-input/src/lib.rs` | 0 |

`unsafe_budget.toml:287` still registers owner as 11. Register exactly 14 as the parent-owned policy follow-up; no blanket ceiling increase is justified. No source or policy file was changed by this review.

## Evidence and limits

Read the saved Spark2 logs: `delivery-red.log` fails to compile because Delivery is absent, so it is an API red, not a demonstrated runtime regression. `delivery-green.log` records six passing tests. `delivery-nested-red.log` additionally records the focused reservation test failing at `!delivery.reserve(true)`. These are retained results, not reruns.

The production pure Delivery helper is exercised for empty work, duplicate reservation, reservation across simulated BUSY/nested polling, retirement and duplicate retirement. The test's retirement without dispatch models cancellation, but does not execute Runtime cancellation/destruction or the native owner. Its queue/status progression is test code, including an explicit front pop after BUSY; it does not prove actual BUSY redelivery timing. Native delivery, cancellation integration, rejection consumption and frontend lifetime conclusions above come from source inspection, not these tests.

`queued-link.log` records a successful optimized release link. Independently hashed the retained ELF:

`c644eab32248a63a74af6cc030e1041c08843eb229130216df48be8b1996bad9`.

The four entries in `queued-source.sha256` match both retained and current shared files:

| Source | SHA-256 |
| --- | --- |
| browser_input.rs | `f8fe8919b670294d891baab35f57525e62b40c5793b8f37e89c3817f9d3b10fa` |
| browser_owner.rs | `aa7968cbdef74f02829d839756e8354510488b6446f120f9a1e999084fe1fb1d` |
| browser_guest.rs | `2eef708f4703a55150af51324baf38ddfe0b26323a1849e7b6f4de75f3d4826c` |
| input tests | `082406a7fb5782d1d11c20c77f25f250205b72e86a49de04e0f722514d6374f9` |

Also compared local/retained services, main, Interaction bridge, Host and NativeView source/header hashes. They match; main, Host and NativeView source/header also match the prior live-01 snapshot. The inspected input/owner/guest differences preserve the narrow scope. No new C++ archive provenance or image-layout certification is claimed.

Both saved `guest-01` and `trace-01` results remain timeout failures with browser acceptance unavailable. Their raw QMP logs independently contain 23 input-send-event commands with matching acknowledgements and a diagnostic baseline-passed record; the generic result structures still report zero checked input because the browser verifier is unavailable. Trace serial records three early input-poll iterations and no frontend dispatch trace. These facts support investigating the polling location, but do not prove that queued delivery now reaches the frontend or that devices supplied usable reports.

Actual focused guest verification must still establish delivery through the genuine owner/C++ path, continued editing after ordinary rejection, IME/preedit and clipboard behavior, and the final rendered state. Neither the successful link nor this source approval upgrades either old guest to acceptance.
