# Owner-local shell window lifecycle

Status: accepted after scoped parent review. Scope: native lifecycle only, not shell
UI or Ladybird multiview acceptance.

The desktop shell owns geometry, z order and retained image readers. App identity
survives close/reopen; window and engine view identities never survive reopening.
`ui/desktop::shell::Registry` reserves a caller-selected initial view ID, allowing
legacy view 1 to coexist with later shell views without reusing its identity.
These IDs are local identities, never security capabilities.

Asynchronous application flush runs outside a desktop borrow. A close token
identifies exactly one outstanding close attempt; failure cancels it, success
removes the scene subtree. Callers stop the corresponding engine producer before
successful finish_close. Registry itself neither calls foreign code nor frees
engine/DMA ownership. Existing SurfacePool/Image synchronization remains intact.
Closing a focused window restores focus to the remaining top window. Programmatic
focus raises the existing subtree, cancels old capture and damages its bounds.
Reopening allocates fresh identities and restores the last observed geometry;
application content and resizing capability must be negotiated again.

Tradeoff: this registry retains closed records for reopening; app history limits
and document metadata belong to the application layer. View IDs are allocated
before scene creation, so failed creates may leave gaps. Overflow is rejected
before creating a window. One owner serializes registry and Desktop mutations.

Regression: ARM host tests cover cancelled/stale/duplicate close replies,
nonreused identities, repeated creates, focus pixels, idle damage and overflow.
Actual ARM/KVM input guest closes on `a` release, restores the underlying focus,
reopens on `b` with the resized geometry and a different view ID, then passes the
existing independent full-raster oracle. This does not establish browser-view
creation/destruction or JS native bindings, which remain separate obligations.

Boot-created windows can be adopted before managed creation or close begins.
Parent review found that unrestricted adoption could reintroduce a retired view
ID after close. The bootstrap phase now ends on successful create or begin_close.
The failing retired-ID regression and five passing ARM lifecycle tests are
retained on the coordinator under `target/parallel-arm-integration/adopt-*.log`.
This adoption policy does not establish live multiview acceptance.
