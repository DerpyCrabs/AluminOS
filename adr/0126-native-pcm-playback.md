# ADR0126: native PCM playback and strict device completion

Status: accepted after scoped parent source and ARM guest evidence review.

Provide a device-independent `drivers/audio::Playback` trait with typed direct
calls and fixed S16 interleaved stereo48kHz/480-frame periods. The initial
virtio-snd implementation owns all transport/queue allocations and performs
PREPARE/START/TX/STOP/RELEASE. This is one output, not a mixer or audio session
server. No Linux/ALSA, fd, socket, new address space or privilege boundary enters
the guest. Codec/WebAudio integration must consume this interface separately.

PCM data is copied into a retained DMA period; completion retires those bytes.
An OK status does not promise that a speaker has audibly presented the samples.
The trait documents that distinction. Queue publication/acquisition and MMIO
ordering reuse the existing platform adapter; failures poison and quarantine all
owners. The strict state machine rejects invalid order and caller period lengths
before publication. Repeated begin/end is supported after orderly release.

A separate ARM audio diagnostic launch admits exactly one modern sound output
plus the existing base devices and a host WAV sink. The firmware sound queues
are never initialized before kernel entry; PCI firmware may enable bus mastering
while enumerating. Therefore sound receives a distinct typed idle handoff and
PCI_CFG reset before BAR sizing/DMA admission, as input does. A launch token does
not grant sound access to another device. This is hardware ownership provenance,
not isolation between native components. No new unsafe operation is required.

QEMU8.2's PCM_INFO handler writes its stream-info bytes but process_cmd publishes
used.len=sizeof(status), violating virtio1.2 §2.7.8. Strict driver validation
exposes the defect in a real ARM guest. A private dependency patch makes the info
handler return its actual written length (including errors) to virtqueue_push.
The driver retains exact completion checks. Existing distro/network/GPU binaries
and pins remain unchanged; only the focused audio launch uses a new pinned build.
This is preferable to trusting bytes beyond a reported completion or masking the
failure in a model. No Ladybird/dependency archive or browser algorithm changes.

Trade-offs: bounded polling and copied fixed periods simplify bootstrap ownership
but are not low-latency mixing or arbitrary-rate streaming. Capture, jacks,
channel maps, event notifications, asynchronous backpressure, media decoding and
browser playback are not established by a tone capture. Actual host WAV samples
are required for this platform gate; guest success alone cannot pass it.
