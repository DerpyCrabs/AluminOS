# Owned completion notifications

Native GPU fences may wait on an independent IRQ notification instead of a
one-millisecond polling timer. The IRQ only prompts inspection: the retained
submission receipt remains the authority for command completion. Display flip
retirement is unchanged.

The retained device owns a bounded registration. Its event contains only an
atomic epoch, a closed flag and a scheduler wait token. Foreground IRQ service
captures the counter before checking the previous observation, releases its
registry lock and local interrupt mask, then wakes waiters. Idle captures and
rechecks the sources; capacity exhaustion forbids idle instead of dropping a
source. The application dispatcher returns between tasks to deliver notifications.

C owns an Arc lease through an immutable callback table. Every deferred payload
retains that lease, including across unlocked polling, binary moves and waits.
Snapshot precedes receipt polling; scheduler registration rechecks the epoch
under WaitDomain's lock. Host signal, payload removal, publication and binary
move notify retained events outside sync mutexes. Waits retain the existing
bounded device-loss check and absolute monotonic deadline. The device gate is
never held across event waiting.

Dropping registration removes the producer and closes/wakes the independent
event. Late IRQs cannot borrow the device. Event leases do not extend permission
to poll a destroyed GPU owner: Vulkan users must still be joined before device
teardown. Failure quarantine and command-memory retirement are unchanged.

The C ABI accepts only Arc pointers minted by the event handle constructor.
Retain requires an existing strong lease; release consumes exactly one. Every
snapshot/wait/notify call borrows a retained, synchronized Event. The serialized
GPU callback transfers one lease into valid caller-owned output storage.

Regression entry points are `scripts/test-completion-event.py` (registration,
raced notification, actual parked waiter, close and C lease lifetime),
`toolchains/mesa/test_sync.py` (the native sync qualification with host thread
adapters), and `cargo test -p aluminos-platform` (idle observation merging).
Hardware latency and shutdown qualification remain separate requirements.

The independent focused review covered the seven added unsafe blocks and their
live-lease/serialized-callback contracts. The lexical inventory additionally
counts five callback type declarations and five function declarations in the
new ABI module (15 total), plus one type and one function declaration in
`mesa_gpu.rs` (four added keywords). This accounts for syntax as well as the
reviewed accesses; it is not hardware qualification or a reserve budget.
