# Desktop input, feed and idle delta review

Parent source review of `7fa1b3a..562275a` (32 commits), preserving the single
address space, direct native calls and frozen browser closure. This is a scoped
integration audit, not full desktop or architecture acceptance.

Ten changed production Rust/C++ files were selected by sorting SHA256 of
`562275a:<path>`, excluding tests, host tools and the parent-authored web assets.
No sampled file changed in more than two commits. The deterministic selection
and supporting review output remain ignored under
`target/parallel-arm-integration/architecture-audit32/`.

| Sample | Reviewed contract |
| --- | --- |
| `personality/derp-desktop/runtime.rs` | Owner/reentry checks precede borrowed clipboard/path conversion; copied values cross the boundary. Transfer completion may finish a Closing view without authorizing producer removal. |
| `personality/browser-shell/FocusProbe.h` | Explicit input-feature assertions alone; scoped roots and released preedit buffers, after an actual completed selection. No repair before the tested chord. |
| `apps/derp/src/feed/requests.rs` | Scalar request ownership, bounded tracking and sticky quarantine; native finish/fence or full stopped proof is required before lease reuse. |
| `personality/browser-shell/ShellView.h` | One in-process PageClient; per-view SessionStorage and optional app-owned image-lifetime profile, with traced GC fields and native retirement. |
| `kernel/src/browser_guest.rs` | Terminal handling precedes diagnostic Host access; counters surround the unchanged nonSMP50µs stall, without enabling SMP or changing idle policy. |
| `apps/derp/src/feed.rs` | One bounded producer lease and atomic owned-event fanout; overflow reconnect requires drained transport and explicit resync invalidation. |
| `personality/browser-shell/Profile.h` | Typed call-local URL/scalar observations; no JS, pumping, retained borrowed URL or serialized native transport. |
| `kernel/build.rs` | Frozen archive group is preserved; separately authenticated shell/app objects and normal audio object extend the OS composition. Only existing AluminOS host notifications are wrapped. |
| `services/executor/src/lib.rs` | Default-false scalar observations execute outside its metadata/mask transaction. Task ABI, queue order, admission and destruction remain unchanged. |
| `kernel/src/browser_idle.rs` | Fixed atomic snapshots, bounded reporting and explicitly unavailable SMP counters; a wait result is never labeled parking. |

I1/I2/I8/I10 remain direct typed ownership contracts. No process, privilege or
memory boundary, guest Linux service, fd-based native protocol or HTTP native
RPC was introduced. Ordinary derp HTTP remains external application traffic;
native window/feed/clipboard calls are separate typed adapters.

I3/I5/I7 retain normal cancellation, GC, renderer join and FIFO completion before
window removal. Unsupported physical output retains coherent logical images
and drains input rather than reusing stale geometry. The parent independently
replays mode77 and the focus71 capture; this is not general component restart or
DMA-platform acceptance. Scene Images and existing device fences remain intact.

I4/I6/I9 receive no new driver in this delta. Board selection and oneCPU8GiB
composition remain explicit. I11's new unsafe sites are recorded in ADR0128/0130;
idle modules add zero and do not weaken existing ceilings. Host-notification
wrappers preserve primary forwarding and do not replace browser algorithms.
The hack ledger is empty, with no expiry or milestone relaxation.

I12 evidence includes strict raw-process/QMP/capture replay and actual native
idle categories. Legacy-stall, callback and wait elapsed times overlap; the
observations neither rank per-view cost nor establish Linux-relative performance.
Default-disabled and enabled kernels were independently authenticated. Parent
ARM suites, explicit image builds and bootstrap source policy pass; source lint
does not prove these ownership contracts by itself.

No new blocking architectural drift was found in this sample. Concrete remaining
work includes reliable normal lazy-editor readiness, live feed unsubscribe and
veto behavior, navigation/history, broader editor input, picker/export and video.
Four40's stronger post-handoff directory step is not accepted from its narrower
passing run. No CPU-video archive replacement, browser algorithm wrapper, refresh
change or new idle policy is authorized by this review.
