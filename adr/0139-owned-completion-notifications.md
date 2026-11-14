# Owned completion notifications

Native GPU fences may wait on an independent IRQ notification instead of a
one-millisecond polling timer. The IRQ only prompts inspection: the retained
submission receipt remains the authority for command completion. Display waits
use the same notification lease, but independently recheck the flip notifier
before releasing scanout ownership.

The device owns a joined IRQ service worker. A separate source-only event wakes
it to acknowledge owned CE, GR and display latches through the serialized owner;
software receipt notifications do not trigger MMIO service. This also drains
late interrupts after a client has already retired the corresponding receipt.
The worker stops and joins before owner/event release or final device-loss
publication. Notifications never authorize resource reuse by themselves.

Both direct and scene presentation snapshot the event before checking GPU and
display progress. Normal pending work parks; the bounded timeout is a watchdog.
An observer that retires work publishes progress outside queue locks, so another
waiter does not depend on a later hardware interrupt for an already observed
transition. NVDEC appends a host semaphore acquire and non-stall IRQ after its
release; firmware supplies the decoder runlist's notification vector. Its
fence and FIFO retirement remain independently authoritative.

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

Additional executable fixtures: `toolchains/mesa/test_irq_worker.py`,
`test_present_wait.py` and `test_wsi.py` cover source isolation, raced parking,
failure/join, independent render/display checks and retained presentation leases.
The SMP A2000 direct-present run is retained under
`target/remote-evidence/mind/run.5oKIuQAh/`: host validators passed and neither
GPU nor display watchdog fired. This is not physical visual verification or a
Linux performance comparison.

The expanded Mesa qualification is retained under
`target/remote-evidence/mind/run.ZoChWCyX/`. It passed host validation, pixel
readbacks and four compositor lifecycles with process memory restored after
each; native workers executed on all four admitted CPUs. This required an
explicit libc joiner release followed by off-stack TLS reclamation. The earlier
failure is preserved under `run.Zqii7Gtu/`; no plateau threshold was relaxed.
Rebuild the matching probe runtime with `scripts/remote.sh engine-build --runner
spark-2 --target x86_64 --case mesa-nvidia`, then use its printed manifest for
the normal Mesa build and VFIO run.

NVDEC notification integration passed the H.264 exact NV12 readback, mixed
GR/NVDEC ordering, compositor lifecycle and shutdown gates in
`target/remote-evidence/mind/run.1YO0s4hx/`. Queue notification watchdogs did not
fire in that run; this does not replace the browser video regression.

The independent focused review covered the seven added unsafe blocks and their
live-lease/serialized-callback contracts. The lexical inventory additionally
counts five callback type declarations and five function declarations in the
new ABI module (15 total), plus one type and one function declaration in
`mesa_gpu.rs` (four added keywords). This accounts for syntax as well as the
reviewed accesses; it is not hardware qualification or a reserve budget.
