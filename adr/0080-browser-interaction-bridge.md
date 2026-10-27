# ADR0080 — Synchronous browser Interaction C bridge

Status: implemented and focused Spark-verified; kernel activation and guest input acceptance remain parent-owned.

## Decision

`personality/browser-interaction` adapts the frozen `interaction-v1.h` directly to
`aluminos_interaction::Interaction`. It creates no Interaction, clipboard,
composition engine, dispatch queue or frontend editor. One backend closure
borrows the system's persistent real owner. The runtime retains only the most
recent opaque Rust session issued through this bridge, because SessionId has no
public constructor. Matching that token is necessary but never sufficient:
operations and is_current also consult the real service. System focus changes
outside the browser therefore invalidate browser calls immediately.

## Frozen parent API

```rust,ignore
pub unsafe trait NativeServices: Sync + 'static {
    type Mask;
    fn is_owner(&self) -> bool;
    fn enter_native(&self) -> Self::Mask;
    fn with_interaction<R>(&self, f: impl FnOnce(&mut Interaction) -> R) -> R;
    fn fatal(&self) -> !;
}
Runtime::<Backend>::new(&'static backend) // const, no service allocation
export_browser_interaction!(INTERACTION, Backend, fatal);
INTERACTION.install(&'static runtime);   // exactly once, before C++ entry
```

The macro creates `Activation<Runtime<Backend>>` and exactly these exports:

```c
AluminosInteractionFocusResult aluminos_browser_v1_interaction_focus(uint32_t, uint64_t);
uint32_t aluminos_browser_v1_interaction_is_current(AluminosInteractionSession);
AluminosInteractionResult aluminos_browser_v1_interaction_key(AluminosInteractionSession, AluminosInteractionKeyEvent);
AluminosInteractionResult aluminos_browser_v1_interaction_commit(AluminosInteractionSession);
AluminosInteractionResult aluminos_browser_v1_interaction_cancel(AluminosInteractionSession);
AluminosInteractionResult aluminos_browser_v1_interaction_command(AluminosInteractionSession, uint32_t, AluminosInteractionOwnedText);
```

Rust C-layout descriptors are `Session`, `OwnedText`, `Edit`, `Edits`, `Result`,
`FocusResult`, `KeyEvent`; every field is public and matches the corresponding
header structure. `Edits::empty()` constructs the non-owning empty descriptor.
`Session::from(system::SessionId)` converts without minting tokens. Runtime public
methods are `focus`, `is_current`, `key`, `commit`, `cancel`, and unsafe `command`
with the equivalent descriptor arguments/results. All except is_current require
`&'static self` so owned result releases retain a live runtime/backend.
`Activation<T: Sync + 'static>` exposes const `new(fn() -> !)`, `install(&'static T)`
and `get() -> &'static T`; missing/duplicate activation is terminal.

The unsafe backend implementation must validate the actual engine owner and
context; a constant true check is not an implementation. Mask is the real Host
RAII allocator guard, not a flag pretending to select native allocation. The
exclusive closure must borrow the one actual system service and return without
pumping, yielding, foreign callbacks or unwinding. Root supplies terminal fatal
hooks for both preactivation and runtime violations. Runtime rejects reentry with
an atomic guard, held across foreign selection releases as well.

## Ownership and errors

All native allocation and destruction during conversion, service calls and
owned-batch release run under the backend mask. A boxed batch owns both typed
system edits and C descriptors; descriptor text borrows those immutable owned
Strings until the one batch release. No Rust collection layout crosses C ABI.
Empty/error results are non-owning. C++ must release each nonempty batch exactly
once on the owner thread; forged pointers, duplicate releases and unwinding are
outside the unsafe foreign-caller contract.

Command consumes authentic foreign selection on success, stale errors, and
malformed descriptor/UTF-8 rejection when a release callback is supplied. The
callback runs after the service borrow and native allocator mask end, before a
malformed-contract fatal hook. It cannot reenter. Missing ownership callbacks
for nonempty/allocated text are terminal; the bridge cannot invent a releaser.
Paste accepts only empty non-owning selection. Bounds check nonempty nulls,
isize range and pointer arithmetic overflow. Empty non-owning data need not have
a null pointer. Unknown enums/flags, invalid boolean flags and non-scalar US
labels are contract violations. Valid scalar labels unsuitable for US remain
system InvalidUsKey, including the service's existing released-key semantics.

System errors retain statuses 1–4. No successful empty batch claims document
mutation. Focus preserves old-session Cancel exactly; callers apply it to the
old transient editor even though is_current is false. Copy preserves preedit;
Cut requests deletion after copying; Paste uses the actual system clipboard.
No service instance, clipboard cache or application composition is introduced.

## Verification and unsafe inventory

See `tests/browser-interaction/README.md` and evidence. Spark3 executes real
exports with a real Interaction, actual thread-ID checks, allocator tagging and
RAII guard checks. Three focused tests cover layout, service/export semantics,
and 13 isolated terminal cases. An intentional always-true current-session
mutation fails on real external focus invalidation; restored source passes.
Both C and Rust assert every descriptor field offset, size and alignment.
Freestanding x86 compilation instantiates the six exports with unresolved root
hooks, not fake successful system implementations. It proves compile/layout/
symbol closure only, not actual kernel wiring or runtime browser input.

Production `src/lib.rs` contains 8 unsafe blocks (including one in the export
macro), 3 unsafe function declarations (including the generated command export),
1 unsafe trait, 1 unsafe Sync implementation, 2 unsafe callback pointer types,
and 6 unsafe no_mangle attributes: 21 textual unsafe occurrences. Blocks cover
serialized session cell access, authenticated foreign slices/callbacks, batch
owner recovery/destruction, activated pointer access and export forwarding.
No unsafe policy file was edited; root must account for this crate at activation.

## Remaining parent obligations

- Add the crate/dependency to the actual build and unsafe budget, supply the real
  persistent Interaction owner, actual Host mask and owner-thread/context checks,
  then install and activate the exports once. No current image pins changed.
- Select the compiled C++ derivative and its complete archive set together only
  when ready; preserve the currently linked old browser guest until then.
- Route actual focus, logical keys, clipboard commands and navigation cancellation
  synchronously; apply whole batches before more input. Never double-send consumed
  printable input to legacy entry_key. Honor old-session cancellation, read-only
  editors, unsupported editors and frontend failure statuses.
- Draw transient preedit from owned frontend snapshots at valid view-relative
  caret geometry, clipped to the view, and release snapshots even without geometry.
  Clear stale overlays; do not insert preedit into the document.
- Verify real /browser textarea editing, clipboard, focus/navigation, native
  overlay and input results in the guest. No boot/page acceptance is claimed here.
