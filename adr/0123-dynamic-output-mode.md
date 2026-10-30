# ADR0123: polled typed output mode changes

Status: accepted after scoped parent source and ARM guest evidence review.

The Display owner polls `poll_mode_change` before composing a frame. Fixed boot
framebuffers return None. Virtio GPU acknowledges only DISPLAY in events_clear
before fenced GET_DISPLAY_INFO (virtio 1.2 §5.7.4). A concurrent later event
therefore remains pending. No native message transport or privilege boundary is
introduced. Existing control-queue fences, DMA publication and backing quarantine
remain authoritative for completion.

Enabled selected-scanout size changes update DisplayInfo and require a full next
presentation, even if an existing oversized resource could accommodate the new
viewport. This prevents stale pixels after resize. Cursor is hidden before a
size change; the owner can reposition it using new bounds. Unchanged modes are
coalesced. Disconnect preserves the last usable geometry; general output removal
and multihead policy are deferred. No EDID feature is negotiated.

The existing non-browser GPU diagnostic now polls modes after its panel-ready
marker and renders a known solid frame at the requested geometry. This is a
platform test image, not shell policy. The VNC test uses QEMU's real UI resize
path, verifies fenced guest markers and every scanout pixel. This keeps the
normal headless panel harness compatible while permitting host mode tests.

Trade-off: polling is simple and usable in the current owner loop, but requires
regular caller polling; no IRQ wakeup or arbitrary multihead lifecycle is claimed.
No new unsafe operation or address-space transition is needed.
