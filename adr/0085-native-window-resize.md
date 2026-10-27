# ADR0085 — Native retained-window corner resizing

Status: implemented; focused host verification and actual x86 input guest passed.
Independent review pending. No new unsafe sites.

## Policy

A window owner opts in through `Desktop::set_resizable(id, true)`. Existing
windows remain fixed-size, including the current browser viewport; resizing a
foreign viewport requires its own frontend size negotiation and is not silently
enabled by this change. `Desktop::bounds(id)` returns current outer geometry;
applications can observe it before producing a replacement immutable surface.

The bottom-right 12-pixel corner starts primary-button resize capture and has a
visible eight-pixel handle. The system retains the original pointer and size,
then computes both dimensions from the same complete absolute-coordinate report.
The origin stays fixed. Minimum size is 64×64, bounded by available output space;
smaller already-valid windows remain bounded by that available space. Opt-in
requires an initially fully visible window of at least 12×48. Resizable title
movement keeps the whole window visible so its corner remains reachable.

Root geometry, title width, body clip and handle position are updated together.
The old immutable application surface remains retained and clipped until the
owner replaces it; resizing does not stretch pixels or fabricate app redraws.
Release, input loss, removal or disabling resize ends capture. Other windows
retain the original title-drag policy. No messages, numeric resource authority,
new unsafe code or architecture branches enter the desktop crate.

Creation/enable may allocate and require the caller's existing heap mask.
Pointer resize only updates retained nodes; it allocates no queue or frame. The
native input guest creates state under its real Host mask and presents under that
mask, preserving the established allocator/IRQ contract.

## Acceptance contract

The explicit x86 `input` case now sends 13 acknowledged physical commands:
original title drag, separate corner shrink from 420×300 to 300×220, pointer
return, then ordered `a` and `b` down/up pairs. The guest requires both released
gestures, final focus/position/size, pointer position and ordered key releases.
The completion marker includes `size=300x220`; old drag-only logs cannot pass.

The existing single QMP pump and strict lifecycle classifier are unchanged.
Independent full-raster baseline/final checks include the handle, resized title,
body, exposed old area and cursor. The synthetic peer also rejects an unresized
final raster. Synthetic pixels alone never count as guest evidence.

Explicit x86 Input runs only the affected desktop/guest-state/QMP tests and policy,
following the existing explicit Browser pattern. Default ALL host checks are
unchanged. No ARM target is built or executed under the current user direction.

## Verification and limits

[Focused logs, command and captures](../tests/window-resize/README.md).
The red missing-API test precedes implementation. Host checks cover shrink/grow,
output/minimum bounds, retained image/title clipping, capture cancellation,
reachable handles and rejection of the old drag-only guest sequence.

This supplies real system window resizing, not a terminal, launcher, browser
viewport resize, multi-output layout, app permission boundary or whole-goal
acceptance. Those remain on the roadmap. Independent review remains pending.
