# Native application and compositor audit

Source review at AluminOS `83a733ff`. Paths below are relative to the repository root. The scenarios describe consequences of the control flow. They were not reproduced on a running desktop. The standalone package does not change any of these Rust paths.

## 1. Native teardown can report success with live graphics clients

**High impact if the upstream join contract is missed.** In `kernel/src/native_application.rs:201–240`, `stop` removes STATE under STATE_LOCK **before** checking GPU leases and screen claims. A nonzero count logs a warning. A claim also triggers scanout release, but neither stops output destruction, owner reclaim or backend shutdown. Even an unsuccessful ANV reclaim can be followed by the verified shutdown message. USB services do get an explicit join. A late NVIDIA release calls `with_state` (114–120, 240–248), which asserts the state is installed. It can encounter null or a later installation. The surface Arc retained by `surface_owner` (473–485) protects the Window, independently of the graphics owner.

Close admission before teardown. Retain the state needed by disconnect and release until consumers and producers have joined and claims have drained. A join failure or outstanding claim must prevent destruction and the success marker. Exercise a held graphics lease, a still-connected swapchain and a late duplicate release.

**The normal browser path already orders several joins correctly.** `kernel/src/browser_guest.rs:977–1003` joins compatibility runtimes, camera, game and disk consumer before browser close. `toolchains/cxx/current/services/KernelBrowserEntry.cpp:1146–1159,757–779,642–665` joins the frontend, web host and network before requesting GPU stop and joining the compositor. In `kernel/src/browser_owner.rs:400–424,1453–1466`, a stop request switches the next tick to GPU retirement. It polls completed frames, all-output readiness, pending acknowledgements and painting before shutdown. It has no local producer ledger. Checking only at `quit_after_producers` would be too late because the C++ close path can already have retired the GPU. Keep these drains and gate the **first** stop request. Exclude the retiring compositor from upstream producer tickets or its own join would deadlock.

## 2. Workspace changes can leave pointer capture and relative mode inconsistent

**High impact for input.** Hold a client mouse button, then switch workspace while still holding it. `kernel/src/shell_native.rs:620–635` forwards a changed focus to `BrowserOwner::workspace_focus` (`browser_owner.rs:266–271`). That calls `focus_view`, which changes focus and queues notifications without clearing `view_capture` (`browser_input.rs:264–284`). Even `composition_changed` (251–262) calls a retention check for decoration/popup capture only. The client pointer path prefers `view_capture.unwrap_or(hit)` until the last release (337–359). An off-workspace client that remains mapped can still receive events through `shell_native.rs:798–800`. This native early return also bypasses the later browser configure check.

Relative input has a second owner. `native_application.rs:393–398` sets both a per-window flag and a global intercept. Focus loss and the asynchronous hide/close handlers clear the intercept (`desktop_window.rs:503–505,678–685,1055–1057`). They leave the window flag set. `window_poll` (501–511) can then convert absolute coordinates to deltas using the shared previous position. Between a hide request and its application, `route_input` (142–181) can strip more raw deltas even after the queue purge (367–370).

Reconcile focus, capture, drag and relative mode at the committed transition. Deliver releases to the former target before discarding its mapping. Validate the target again on dequeue. Keep the shell editor, popup and window-manager grabs distinct from native client focus. Test switching, transferring, hiding and destroying while held, including a busy input queue.

## 3. Native visibility and pending events can diverge from the mapped desktop

`native_application.rs:329–343,378–383,400–407` registers an Arc with a checked native ID. The provider visibility callback updates one `s.visible` and queues a focus event. It does not forward the transition to `desktop_window::set_visible`. Showing A then B then hiding B leaves the direct-input target empty even if A is still shown. The desktop creates its separate registry mapping on a GPU or software frame (`desktop_window.rs:817–872,927–958`), applying launch workspace, decoration and geometry there. Hiding removes that mapping and showing waits for another frame. Callers using a separate desktop visibility path may therefore see different behavior from provider-only callers.

Destroy removes the window and clears the single target but leaves `s.events` intact. Unlike the desktop queue, the final pop at `native_application.rs:544` does not revalidate the destination. A queued focus or key event can outlive its window. Use a single live handle per native window, commit mapped geometry and visibility on the owner, and purge or revalidate pending input before delivery.

## 4. A retired top-level swapchain can block subsequent software paints

In `desktop_window.rs:892–901` GPU adoption records a nonzero chain. Retirement rechecks the chain after taking a GPU snapshot (979–1053). The subsurface path removes its chain. The top-level path replaces content but leaves the matching chain in `mapped`. Subsequent software frames for the same live ID return at 911–915 because the chain still looks active. The assignment to zero at 975 is unreachable in that case. After successful snapshot replacement clear only the matching chain under the same state borrow. Test GPU → retire → software with the same window and a late retire from a preceding chain.

Preserve the existing ordering boundaries. Adjacent software frames coalesce, adjacent mailbox frames merge damage only for the same window and chain, and over 64 regions becomes full damage (336–355,386–435). A blocked window does not block every other window (573–608). Hidden publications may be acknowledged without scanout (748–775). Those acknowledgements must not produce display-latency samples.

## 5. Poll arithmetic can discard an earlier valid deadline

`compositor_deadline.rs:2–8` checks `now + poll_ns` before considering the renderer. For `now = u64::MAX - 2`, `renderer = now + 1` and `poll_ns = 4`, the result is None. Callers in `browser_owner.rs:452–492,1463` take the fatal path. This is a boundary defect, unlikely at normal uptime. Saturate the poll bound and clamp expired renderer deadlines to now. Keep the existing busy, polling, idle and exclusive-scanout policy, the hidden-view timer suppression and the observe-before-poll epoch protocol (1456–1477). The renderer timer alone does not track queued native damage or input timestamps. Use the submitted sequence and a real completion timestamp for latency.
