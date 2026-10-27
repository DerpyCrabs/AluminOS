# ADR 0036: retained native window policy

Status: IMPLEMENTED, host-tested; guest integration pending.

Keep window order, focus and pointer capture in one system-owned Rust component.
It consumes the native input trait and mutates the system scene by direct calls.
Raising rotates a scene's sibling order without replacing node IDs or detaching
children. This adds no renderer-specific or hardware-specific policy.

The first policy is primary-click focus/raise and title dragging. A lost report
cancels capture and invalidates pointer coordinates rather than inventing a
release or allowing stale coordinates to move windows. Only after both axes are
known is the cursor shown. Body clicks do not drag. Windows must initially start
on their output; dragging keeps titles reachable.

A dedicated safe crate makes the same behavior testable without MMIO and usable
by native frontends. This temporarily leaves app authorization, multiple outputs,
resize and text decorations out of its API. These remain roadmap items rather
than simulated capabilities. Keyboard/IME/clipboard dispatch belongs to the
system interaction component and focused frontend, not to the device driver.

Evidence and exact limitations: `ui/desktop/README.md`. Zero unsafe code.
Actual guest input, live framebuffer redraw and integration review remain gates.
