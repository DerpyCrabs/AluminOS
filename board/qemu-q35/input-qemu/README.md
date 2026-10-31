# Native desktop input correction

The original native emulator is retained at its cea772a1… pin. The separate
75421bfe… artifact fixes two failures reproduced through GTK/XTest in a private
X server and network namespace, without attaching to the visible VM or display.
Only the local desktop contract selects it; ARM and ordinary x86 test emulator
identities remain unchanged.

GTK's CPU Cairo display and Gdk events use logical coordinates. Multiplying
those coordinates by the widget's device scale doubled a scale2 click. The
correction keeps Cairo input in logical units; the existing GL path is unchanged.

The original virtio-input device silently discarded complete reports when the
guest's64-entry ring filled. The correction retains unpublished reports and
retries on the guest's existing queue kick. Adjacent complete X/Y motion reports
can replace each other, without crossing button, keyboard, wheel or report
boundaries. The host backlog is bounded at4096 events; exhaustion/oversized
reports mark the device broken/NEEDS_RESET rather than fabricate completion.
Guest queue size, ABI, driver bounds and device handoff are unchanged. Reset
clears the old pending epoch. Migration of pending reports is not qualified.

Apply the two patches to a **copy** of the authenticated native audio source,
and copy `input-reports.h` into `hw/input/`. Authenticate before and after:

```sh
python3 -B board/qemu-q35/input-qemu/verify-source.py ORIGINAL --base --binary ORIGINAL_BUILD/qemu-system-x86_64
python3 -B board/qemu-q35/input-qemu/verify-source.py COPIED_SOURCE --binary INPUT_BUILD/qemu-system-x86_64
python3 -B tests/x86-platform/test_input_reports.py
```

Use the existing native audio build's compiler/link flags. The actual isolated
build is `target/x86-desktop-input-build/`; compile/link commands and proof of
the two changed objects are retained there. `source-lock.json` authenticates
both changed sources and the new header. All other source/object inputs match
the native audio build; no installed QEMU or original binary was overwritten.
A rebuild with different paths/dependencies needs a separately reviewed binary
identity, rather than bypassing the launch pin.

The guest also coalesces adjacent unadopted pointer moves, protecting the queue
front and all edges. Its shell retains preferred bounds across temporary mode
contractions, while explicit user geometry replaces that preference.

Reproduce with `scripts/test-desktop-input-isolated.py IMAGE NEW_OUTPUT` and
explicit `--qemu`, `--backend`, `--frontend`, `--media`, `--tools`, `--roms`
paths. IMAGE contains the frozen FAT, matching HTTPS fixture and original file
manifest. Tools are private Xvfb/xdotool; the helper creates its own display and
network namespace and never attaches to an existing display, service or VM.
Use `--gtk-scale 2` for HiDPI. The original negative additionally selects
`--qemu-kind audio --expect-backlog` with the matching original image.

Raw failures and final results are under ignored `target/desktop-click-fix/`.
The old HiDPI run misses the title; the original pointer burst delays the
launcher. Final verification requires actual popup pixels, complete restored
body pixels and current overlay geometry, then acknowledged QMP quit and owned
process cleanup. Logical bounds alone are insufficient. No change is applied
to a user's running desktop by this build or test.

Final `final-hidpi04` passes at GTK scale2: the intended title point is exact,
the post-burst launcher renders, and2366x1273 ->640x480 ->323x258 ->2366x1273
restores both the preferred window bounds and byte-identical document pixels.
QMP quit/exit0 and owned-child cleanup pass. Earlier logical-only/stale-scanout
qualifier failures remain retained rather than being promoted. Spark2's separate
headless mode/gesture regression also passes, including responsive Page
viewports, restoration, dragging/resizing, suspension and secondary retirement.
Spark1/Spark3 ARM-native geometry, input and production owner/feed contracts pass.

The subsequent visible handoff ignored mouse clicks; those scoped passes did
not qualify it. The available logs do not establish a VM freeze or absence of
guest button events: console diagnostics can omit records when busy.
Its raw state is preserved in `target/lq-1793453236401824736/`. Current launcher
policy uses KVM, exact GTK scale1 pixels and the existing port3001 server through
the explicit HTTPS gateway. It never starts or reconfigures that server.

Private reproduction at 3794×2053 now includes actual GTK/XTest motion from the
failed run, current server responses and real popup scanouts. The final run
`target/early4k-repro/run05-fast-copy/` processed 1,461 guest motion reports,
rendered directory rows and a physical click, and stopped its owned processes.
Pending native mouse moves coalesce only across an unchanged state/target tail;
edges and already-dequeued events remain intact. ADR0134 records the native copy
implementation and its guarded tests. Click-to-popup was 416.502ms; this is still
slow and the original ignored-click failure remains unreproduced. No visible
VM was launched.

The subsequent correction removes event/measurement console work and pixel-proof
generation from ordinary local desktop rendering; existing explicit diagnostic
profiles retain them. Identical immutable image views avoid a redundant damage
scan without changing publication ownership. Genuine native activation can
reacquire a stale connected editor through the public interaction service;
ordinary stale edits still reject. The actual-code regression links the real
Rust service and fails on the previous activation implementation.

Focused checks: `python3 -B tests/browser-input/test_diagnostics.py`,
`python3 -B -m unittest discover -s tests/shell-replay`, and the scene/desktop
Rust suites. The consolidated build and source hashes are retained in
`target/desktop-startup-fix/image-input-fixes/`. It is prepared as the launcher's
default image, with the previous image preserved. No new VM run or overall
responsiveness acceptance is claimed for this correction.
