# ADR0129: native PlaybackStream callback worker

Status: accepted for the scoped ARM decoded-WAV flow and source/lifetime review.
App integration and broader playback/teardown qualification remain open.

Implement the pinned LibMedia PlaybackStream platform interface in a new OS
adapter object. It supplies the documented weak platform factory; original
archives, decoder/mixer/provider algorithms and source remain unchanged. The
object is separately selected by absolute path and SHA256 and linked before the
frozen archive group. Its compile command comes from the authenticated ARM
NativeView database, using the pinned compiler and matching LibMedia headers.
This is a native platform backend, not a browser algorithm replacement.

As in upstream PlaybackStreamPulseAudio, one Threading::Thread serializes control
commands and all audio-data callbacks. Sample selection happens first. Promise
resolution/rejection uses upstream ThreadedPromise. Suspend/drain commands keep
later controls queued until completion. Destruction asks the worker to stop and
retains state until cleanup, without joining or blocking the engine owner.
The worker converts genuine callback floats to clamped interleaved S16 and uses
QueuedPlayback's nonblocking submit/poll. Only that worker yields between polls;
no PCM completion spin occurs on the engine owner. No synthetic tone is produced
inside the guest adapter; the media test fetches/decodes a real HTTPS WAV.

The direct C ABI is a narrow C++ personality boundary to an owned native driver,
not native IPC or a serialized protocol. The explicit profile has one CPU. The
native holder mints nonreused stream tokens, binds one non-engine foreground task,
checks CPU/task/token before every device operation and masks the short operation
without yielding. The engine can reserve a stream, but cannot borrow its DMA
queue. Every submitted960-sample pointer is the admitted adapter's stable owned
array during the call; native code copies it before return. No raw DMA mapping
escapes. Failed owners/queues remain quarantined; no privilege/address-space
boundary or Linux/ALSA service is added.

The new kernel file's12 unsafe sites cover retained publication, the explicitly
single-CPU Sync implementation, C ABI exports and one authenticated input slice.
They do not expand the existing driver/architecture unsafe budget. Ownership and
pointer-contract changes require review before acceptance; lexical budget success
alone is not a lifetime proof.

Playback time is a monotonic estimate from native host elapsed time capped by
accounted submitted/retired+queued frames. The device completion latency hint is
not treated as an audible presentation clock. Drain waits for the accounted
elapsed interval and DMA retirement; discard requests STOP before retirement.
No physical-speaker synchronization or arbitrary audio backend latency guarantee
is claimed. Fixed S16 stereo48kHz/10ms periods are the initial output shape.

Two explicit profiles are preserved:2GiB for the initial bounded Spark1 attempt,
and8GiB for user-authorized qualification after the LLM workload was stopped.
The2GiB original-hook run reached the media page but could not allocate a256MiB
aligned accepted-allocator arena (61191free pages vs65536required); its entire
failed source/run is retained. Neither allocator nor browser algorithms were
tuned to hide that limitation. Both profiles use their own loopback18443 TLS
fixture and private sound+network QEMU build; existing profiles and pins stay
unchanged. Spark3's proposed qualification handoff was never started.

The first genuine run exposed a startup extent loss because the new adapter had
ignored target_latency_ms. The corrected backend honors the requested priming
interval and anchors elapsed time at first accepted PCM, without inspecting
sample values to guess readiness. Strong known-source capture now passes19460
of the expected audible frames and all47920nonzero input samples; the earlier
weaker pass/stronger red remain archived. These are scoped media results, not
full codec parity.

A pulled callback result is owned by StagedPeriod until submit accepts it. Busy
and errors preserve it; a subsequent prepare cannot pull another callback.
Drain includes that staged data, while discard deliberately drops it. The shared
production helper passes1000 bounded Busy retries; a drop-on-Busy mutation fails.
Device PCM ownership and callback-result ownership remain distinct lifetimes.

The parent matched the actual v6 source/object/compiler provenance and the
descriptor's76 archives plus bridge/resource to the frozen guest manifest,
inspected its rendered Ended state and independently checked19460audible frames
with50.0-sample half-period. The12 unsafe sites preserve the owner/CPU/mask and
borrowed-pointer obligations described above; this is not a full milestone audit.
Parent review also fixed inherited direct-build object selection in the negative
control and inconsistent fixture endpoint declarations. ARM regressions fail
before both corrections and pass after them; source policy and the complete
xtask suite pass. The waveform and negative data remain under coordinator
`target/parallel-arm-integration/browser-audio-review/` and the dedicated Spark1
run paths in the adapter README. No native process or address-space boundary
was added, and the frozen browser algorithm archives remain unchanged.

Discard uses the driver's explicit STOP/RELEASE flush operation. The device may
retain queued I/O after STOP, so waiting for TX before RELEASE can deadlock.
The driver retains DMA until RELEASE and the pending TX used status have both
been acquired; a missing TX completion after successful RELEASE quarantines the
device. The bridge accounts those retired frames without treating them as audible.
Normal drain still acquires TX before STOP/RELEASE. Real ARM pending-discard and
reopen evidence is recorded in `drivers/audio/VERIFICATION.md`; this alone does
not qualify an explicit pending-discard call through the browser consumer.

The explicit diagnostic-controls object/profile adds two test-only unsafe sites:
one scalar extern declaration and its call from the authenticated engine task.
The lexical file budget is therefore14; the normal12-site PCM ABI is unchanged.
BrowserOwner calls after releasing every State borrow and IRQ mask. The separate
object pins the real decoded PlaybackStream with an owned RefPtr under a short
mutex; public async discard and pin release happen outside that mutex. Physical
diagnostic keys request those controls. The original engine archives are untouched.

At discard request, that object deliberately defers routine TX acquisition until
the discard control owns it. This is a deterministic scheduling interleaving for
a genuinely submitted, driver-owned period, not fabricated data or a claim that
the samples remain physically inaudible. The same public promise/control worker
and native STOP/RELEASE completion path execute. The normal object compiled from
the updated source without this flag remains byte-identical to accepted v6.

Parent scoped review accepts these two diagnostic-only scalar sites. It verified
that the matched red/green frozen sources differ only in browser_audio.rs,
authenticated the diagnostic source/compiler/flag/object provenance, and checked
the no-flag object SHA against v6. ARM thirteen-test browser replay passes with
the actual public-control serial and final Ended raster. Independent WAV checking
finds23742 audible frames at440Hz; the final rendered state was inspected. Raw
review data stays under ignored
target/parallel-arm-integration/audio-discard-control-review/. This accepts the
explicit public method with its declared test interleaving; ordinary HTML
destructor behavior and combined Derp/video semantics are not substituted.
