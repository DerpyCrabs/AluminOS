# Native mixer, presentation and firmware boundaries

The kernel owns each audio output and admits application workers on its selected
CPU. Each open stream has a distinct owner, token and playback epoch. A completed
mixed period credits only the clients that contributed samples in that epoch.
The single-producer rings, volume arithmetic and receipt accounting use safe
Rust. Native calls lend one aligned stereo period through return. The driver
copies it before returning. Volume and mute exports accept scalar arguments.

The HDA controller requires register access from its playback worker after PCI
discovery on CPU0. Converting a claimed BAR to a retained mapping authenticates
the lease and its extent while the bootstrap host owns configuration. Each later
access checks register bounds, overflow and alignment before the volatile
operation. The HDA owner must serialize register access, keep memory decode and
the mapping live, and exclude function reset until retirement. The playback
worker and retirement share a device gate. Command rings, descriptors and PCM
slots occupy distinct ranges in the retained DMA allocation. A stopped stream
alone does not authorize reclaiming the allocation while command DMA is active.

The scene publication ABI borrows the producer image and incremental-present
rectangles for the call. It copies bounded damage metadata, retains image
ownership through submission and releases displaced mailbox images. Direct
presentation borrows a retained surface on the scene owner. Release must wait
for the output's retirement. The SDL event adapter writes one event into the
caller's writable output slot. The browser's page-to-view registration uses
integer identifiers and removes the entry when the native view is destroyed.

Platform power sampling executes AML on CPU0 in foreground context. The first sample follows namespace initialization. A masked bootstrap defers
AML sampling to the next sleepable foreground refresh. A sampling guard excludes concurrent
refreshes, and callers on other CPUs read the cached typed result. The C
interpreter writes its result into caller-owned storage without retaining a
pointer.

Independent review covered the driver, firmware and FFI changes and the exact
per-file ceilings in unsafe_budget.toml. Review found three defects. Retirement
now retains the HDA handle on a busy or wrong-home attempt and remembers a
terminal hardware stop failure. Both GPU publication producers now compile
against the same C declaration. AML sampling checks the host mask depth, and
the page-to-view map uses local preemption exclusion. The reviewer rechecked
these changes and approved the ceilings.
