> WITHDRAWN, 2026-10-29 user scope clarification. This prototype replaced the
> frozen owner-local ImageCodec with new workers, exceeding OS-limit removal.
> Its implementation, link wrapper, ABI hooks and selection path were removed.
> The text/evidence below is historical only and does not define acceptance.
> Ordinary browser images never enabled it; remote invocation snapshots retain
> the experimental source for traceability. Preserve original Ladybird semantics.

# ADR 0119: OS ImageCodecPlugin adapter over frozen decoder archives

Status: Draft — independent design review permits bounded implementation; no
production decoder transfer or guest acceptance yet.

## Problem and scope

The frozen AluminOSBrowser ImageCodec queues a lambda containing a non-atomic
Core::Promise on the owner. Moving that opaque lambda would violate its ownership
contract. However, LibWeb exposes public ImageCodecPlugin::install, and Engine.cpp
calls it externally once. The absence of a split in the old lambda does not imply
that every new OS-side adapter is forbidden. Independent source review confirmed
this public plugin boundary as a technically viable direction.

The user delegated the sound longer resolution of absent service-role pthreads
while retaining archives. As with the accepted native HTTP task, this requires
an additional OS service execution path. It is not evidence that the frozen
ImageCodec already spawned a decoder pthread. Preserve that distinction in final
acceptance and do not describe the new adapter as placement of an existing task.
The hard immutable inputs remain byte-identical: all Ladybird/dependency archives,
existing bridge, mlibc pin and official Speedometer assets. Add a separately
compiled personality adapter, not a source patch or replacement decoder algorithm.
No thread migration, preemption, IPC, process, daemon or x86 SMP is introduced.

## Proposed binding and ownership

Inspect and retain the actual frozen Engine object relocation before implementing
link-time wrapping of the public install symbol. A wrapper may substitute one
permanent OS plugin and call the real installer once. It must not mutate s_the,
vtables, instructions or archive members. Record the wrapper and additional
object in the effective image manifest: immutable archives do not mean unchanged
program behavior. Use the exact frozen headers, ABI flags and compatible compiler.

Keep promises, user callbacks, their refcount operations and destruction on CPU0.
Use monotonic keys into an owner-only promise registry. Admission copies the
borrowed input into an owned ByteBuffer, as the current adapter already does;
transfer that unique buffer and key to a fixed off-owner decoder worker. Reuse
frozen Gfx decoder implementations. Destroy decoder/intermediate references on
that worker before publishing the decoded result. Transfer completed results by
ownership with release/acquire ordering; build/deliver promise callbacks only on CPU0.

Do not mark arbitrary DecodedImage, Function or browser Task as Send. Prove the
closed set of actual decoder result paths, including Bitmap destruction callbacks,
ColorSpace/Skia objects and error storage. Keep C++ construction/move/destruction
in compatible C++; Rust sees only a narrowly authenticated ownership token.
A worker executing C++ requires authentic personality/MLIBC TLS and registration;
NativeHTTP's Rust-only ProbeTls cannot be reused. Inspect the nearest existing
Threading/pthread path before choosing worker creation. BackgroundAction is an
alternative only if its promise and destruction paths satisfy the same contract;
its mere presence does not prove cross-CPU safety.

Use eight admission slots. Each accepted job reserves its own completion slot,
8 MiB input allowance, 32 MiB decoded bitmap allowance and 128 frame descriptors.
Thus service-retained inputs are at most 64 MiB, decoded backing at most 256 MiB,
and descriptors at most 1024, including queued, executing and owner-held results.
Reject oversized input before copying. Check positive dimensions, checked
width*height*4*frame_count and frame count before the adapter frame loop; check
actual bitmap sizes before publication. Frozen PNG create eagerly reads frames,
and JPEG XL frame_count can decode frame0/all frames. These calls precede the
adapter size check; the reservation limits published/held results, not peak
codec-private allocation or work before rejection. Decoder-private transient allocations are not
covered by this retained-result bound; only one decoder runs at a time. Do not
claim a hard whole-decoder heap bound over unchanged third-party implementations.

The completion slot remains reserved until owner callback/destructor completion.
No accepted job ever waits for completion space: publication replaces that job's
worker state in its already reserved slot. A second result for a job is illegal.
Cancellation marks the slot, but does not create a second terminal or release its
budget; the worker publishes one cancelled result after dropping decoder state.
Shutdown stops admission, requests cancellation and continues owner drain/ack
without invoking user callbacks until the worker reports exited. CPU0 then joins
and retires its promise registry. Never block in join while completion retirement
is required for exit. A nested shutdown request is deferred until the outermost
callback returns. Dependencies outlive all slots, callbacks and the worker.
No foreign callback or scheduler switch may cross a native metadata guard.
Rust unwind must never cross Gfx/C++ frames. Decode errors are ordinary results;
arbitrary foreign assertions remain explicit fail-stop until independently solved.


## Closed transfer payload and thread lifetime

Use a dedicated personality-registered `Threading::Thread`, not BackgroundAction.
CPU0 holds the Thread reference through join. The action captures only the closed
worker endpoint, never Promise, owner registry, EventLoop or arbitrary callback.
An explicit one-spawn placement reservation uses the caller's policy over the
discovered CPU set before native thread publication; failures consume/clear it,
and unrelated spawn order cannot select its home. The focused four-CPU payload
fixture deliberately selects CPU3; that number is not a production codec rule.
One-CPU operation shares the owner's home through the same interface. No migration.

The frozen dispatcher admits BMP, GIF, ICO, JPEG, JPEG XL, PNG/APNG, TIFF, TinyVG,
WebP and AVIF. Direct raster loaders create allocator-backed Gfx::Bitmap; ICO
uses BMP/PNG, TIFF's orientation/CMYK conversion ends in allocator-backed Bitmap,
and TinyVG's VectorGraphic::bitmap uses Bitmap::create. Bitmap's allocation
constructor installs only `[data,size] { kfree_sized(data,size); }`. Arbitrary
Bitmap::create_wrapper is outside the accepted result provenance. All decoder,
painter and input references are destroyed before publication; references among
frames travel together, and no worker alias survives publication. The source inventory is retained in
[decoder-result-source-inventory.json](../tests/runtime-performance/smp/decoder-result-source-inventory.json).
Independent closure review and actual lifetime tests remain required before
enabling cross-CPU result transfer.

ColorSpace's SkColorSpace::Make(profile) either selects an immutable singleton or
copies transfer-function/matrix values into MakeRGB. The frozen SkColorSpace
stores those values, hashes and SkOnce-protected lazy destination fields, with
atomic reference counting; it retains no pointer to borrowed ICC input.
`AK::Error` is not a transfer payload: its StringView can borrow storage. Consume
all decoder errors on the worker and publish a closed error enum. CPU0 constructs
one static rejection message per enum value. Detailed borrowed strings never
cross CPUs. Ordinary failures preserve reject semantics; diagnostic wording may
change and is part of the new OS adapter's declared behavior.

C++ move/destruction occurs outside Rust metadata guards. Rust owns only a
private, single-use token whose constructor is unavailable to other adapters;
the endpoint lifecycle and slot state authenticate each handoff. Neither
DecodedImage nor Task gains a blanket Send implementation. Result budget ends
when CPU0 moves the result into the promise and its completion destructor ends;
subsequent browser retention belongs to the browser, not the service queue.

## Ordered evidence before full-browser rerun

1. Frozen relocation, source/compiler ABI and effective link input manifest;
   unchanged original archive/member hashes. Build only on spark2/3, jobs<=8.
2. Focused actual adapter decode on a non-owner CPU with authentic TLS; CPU0
   resolution/destruction; valid PNG/JPEG/WebP and animation plus malformed input.
   Hold decoded output across nested owner callback and prove delayed retirement.
3. Bounded admission, cancellation and shutdown; no promise access off-owner,
   no lost owner wake. Negative controls must fail before each passing gate.
4. Independent source/raw review before Google images and final matched benchmarks.

Unsafe additions require an explicit budget and evidence before code. Component
crates remain forbid(unsafe_code); architecture mechanisms stay in arch/board.
The current HTTP-only Google/Speedometer candidate is separate evidence and must
not be relabeled as decoder-parallel acceptance.

## Focused implementation boundary

The standalone Decode/Endpoint objects are not selected by normal browser builds.
An explicitly pinned build manifest may be frozen by xtask only for the ARM
smp-browser-owner probe. Original browser inputs remain a separate unchanged
manifest. The initial probe uses a real personality Thread and authentic TLS,
decodes one known PNG, then reads and frees its Bitmap on CPU0 after worker join.
Its first negative gate requires CPU3 while the unchanged round-robin allocator
places this fifth child on CPU2. Only a failures=1 result qualifies that negative
control; a decode or payload failure does not prove affinity enforcement.

unsafe_budget.toml adds exactly two Rust unsafe keywords in browser_smp_probe:
the declaration and call of the frozen C++ probe. No blanket Send assertion is
introduced. C++ additions stay in personality/image-codec and are recorded as
separate foreign objects; they are not covered by a claim of Rust memory safety.
The probe is not production plugin wiring or full decoder acceptance.

## Owner plugin implementation sequence (2026-10-29)

Add a separately compiled ImageCodecPlugin subclass with an owner-only bounded
promise registry and a distinct WorkerState containing only Endpoint, completion
flag and native notification function. The pthread captures WorkerState, never
the plugin/promise registry. Owner poll converts ready results into captures;
run may resolve/reject only on owner, and destroy releases Promise references
before acknowledging the Delivery. The slot remains occupied through nested
callbacks and destructor reentry. Close suppresses subsequent user callbacks;
join is permitted only after all deliveries/captures retire and worker exits.
Endpoint mutex/condition destruction occurs after worker join and full retirement.

First qualify that subclass with a focused owner-local capture queue; this does
not qualify native executor reservation or public install wrapping. Then wire
the existing executor source notification and reserve eight additional native
slots before enabling the public installer wrapper. Original archives remain
separate immutable inputs; new objects and any link wrapper are explicit inputs.

Independent plugin review found a final-notification race before production:
the worker action notifies before frozen Thread publishes Exited. Once all
owner results/captures retire and the action completion flag is acquired, join
the authentic pthread directly; do not wait for has_exited and another notify.
This join may cooperatively wait for the thread epilogue, which has no owner
callback dependency. retire is not advertised as wholly nonblocking.

## Native executor integration boundary

Reuse the existing Runtime::notify_source and owner-local try_enqueue_native
path used by native HTTP. Reserve eight additional native slots when codec
objects are explicitly selected, before constructing the Runtime. HTTP retains
its own160lease bound; the codec's Endpoint retains its eight-slot bound through
capture destruction, so their combined reservation cannot be overcommitted.
The codec worker may only publish Endpoint results and notify_source; it never
enqueues a Promise-bearing capture. Owner NativeServices::poll calls the codec
poll hook only after all Rust service state borrows and IRQ masks have ended.
The C++ plugin pointer stays owner-local; Rust does not dereference it or grant
it Send. Registration precedes worker start, and clearing the poll hook follows
close, capture drain and authentic worker join. Callback hooks must not hold a
Rust RefCell/lock borrow across foreign calls or nested executor dispatch.

Before public installer wiring, exercise this with actual executor parking and
remote completion wake, including already-ready-before-park and in-wait arrivals.
Keep the current hook-queue evidence as a prerequisite, not as that proof.

Executor bridge implementation budgets six additional unsafe tokens in
browser_owner.rs: two export attributes, the enqueue ABI declaration/body,
and the foreign poll declaration/call. Enqueue accepts only an authentic
owner-local Plugin capture into the reserved native quota; no Send assertion.
Poll is a static separately linked entry, called owner-only without a service
borrow or mask. The C++ owner-local active pointer is attached before use and
cleared only with no pending or active captures. The worker never reads it.

Focused executor fixture exception: it switches from the hook queue to the
real Runtime while its worker is alive but idle, and detaches before final
close/join to exercise the earlier lifecycle fixture too. No pending requests
or captures exist at detach; worker never reads active_plugin. This does not
change the intended production install-before-work and detach-after-drain/join
lifecycle. Source review accepts the bounded fixture exception.

Actual executor checkpoint stage4-codec-executor.json passes32sequentialPNG
requests with32remote notifications,30wait entries,3WFI/SGI observations in this
run. Those counts are observations, not deterministic wake-race coverage.
Public installer, nested dispatch/destructor reentry, queued/working cancel,
combined-quota saturation and multi-format tests remain unqualified.

## Nested dispatch and Promise destruction gate

Extend the focused actual-executor fixture with two queued decodes: first
resolution dispatches the second while retaining its image borrow. Then submit
eight requests, discard external Promise references, and let the first Promise
callback destructor attempt a ninth admission and dispatch a peer. The ninth
must be rejected until the first capture destructor ACKs its delivery. A
separately pinned negative mutant moves ACK before Promise clear; require the
explicit released-early marker and guest failure. Restore the original ordering
for GREEN. No production decoder change or new unsafe is intended.

Reentry evidence observation: the negative guest fails the exact ninth-admission
assertion, then times out after the foreign assertion abort; its planned stdout
released-early diagnostic was buffered and is not claimed as observed. Before
GREEN, diagnostics were changed to stderr. The negative source diff shows only
the intended ACK/clear reordering; Probe diff is diagnostic stream only. The
assertion checks immediate rejection and the sole capacity callback increment
from4to5, so this failure specifically detects loss of that retained reservation.
GREEN records destructor-slot=held and both nested dispatch markers. The harness
now requires those markers for explicitly selected codec inputs. This qualifies
reentry, not cancellation or a production installer.

## Deterministic queued/working close gate

WorkerState receives an immutable owned-input/owned-result decode function;
its default remains the real frozen Gfx adapter. The focused fixture wraps that
same decoder with atomic entry/release gates, without accessing Promise or owner
state on the worker. This controls a concrete interleaving: first result Ready,
second request Working inside the wrapper before Gfx decode, six Queued. The first owner callback
closes the plugin while the second remains held, then owner releases the gate.
The in-flight decoder may complete (no preemption); its result is suppressed and
retired, while six queued jobs must skip decode and retire without callbacks.
The gate never holds Endpoint's mutex or a Host/IRQ guard. The decoder function
contract forbids borrowed outputs, exceptions, or production owner dependencies.
A separate negative object removes the queued cancellation check; the fixture
must report eight instead of two decoder calls and fail explicitly after join.

Cancellation result: stage4-codec-cancel.json records explicit negative guest
FAIL with8decoder calls versus GREEN2calls/6queued skips/1callback and joined.
The negative and positive Probe sources are identical; only the cancellation
check differs. All results drain on owner. This final fixture phase is detached
from the real executor and uses its owner hook queue; production shutdown
through the installed executor poll hook still needs qualification.

## Frozen multi-format fixture gate

Embed byte-identical JPEG/WebP/GIF fixtures copied from the frozen LibGfx tests;
retain original paths, sizes/hashes and expected-value source hash in Fixtures.json.
Fixtures.h is a required compiled source input checked by freeze.py. Decode
through the same worker/owner executor Plugin path, checking JPEG pixels, WebP
unpremultiplied alpha/pixel and GIF animation/loop/frame-duration metadata against
existing upstream tests. A separately pinned OS adapter mutant clears is_animated;
only GIF must fail, and the full probe must fail after normal worker retirement.
No upstream archive, decoder, mlibc or Speedometer input is modified.

Format result: stage4-codec-formats.json records the intended negative (JPEG
and WebP pass, GIF fails, explicit TESTFAIL) and all-three GREEN with prior
lifecycle gates. Fixture expectations are independently compared to the frozen
upstream tests. This qualifies only those payloads/properties. Normal browser
images still reject codec object selection; public install wrapping remains next.

## Public install wrapper and focused shutdown integration

The frozen ARM object exports
_ZN3Web8Platform16ImageCodecPlugin7installERS1_; Engine.cpp calls the public
installer from a different translation unit. Link a separate Install object with
--wrap for that exact symbol. The wrapper constructs a native Plugin, attaches
its owner poll hook, starts its ordinary personality pthread (topology-selected
spawn affinity), and passes it to the real frozen installer. No archive rewrite
or replacement of the real registry occurs. The frozen original object remains
owned by its original caller; wrapper stores no reference to it.

The public focused probe installs a real frozen AluminOSBrowser::ImageCodec,
requires ImageCodecPlugin::the() to differ, then decodes through that public
virtual API. The negative wrapper delegates the original object unchanged;
public selection must fail explicitly. Verify both the effective linker command
and actual ELF call destinations before accepting wrapper selection.

On focused outer shutdown, close codec before executor quit. After quit, alternate
actual Runtime destroy-only drain and codec poll/retire until both HTTP and codec
retire, then stop schedulers. Poll may enqueue final destroy-only captures after
quit; no owner borrow/IRQ mask spans it. Join waits only after all owner work is
drained. Detach once after join. Frozen global registry has no uninstall, so the
closed plugin remains retained for image lifetime and rejects later admission;
this is not component restart. Production browser enablement remains separate.

Budget four further unsafe tokens in browser_owner.rs (two declarations and two
calls for authentic close/retire C entry points). No generic Send assertion or
new component unsafe. The installer adds only separately manifested C++ objects.
