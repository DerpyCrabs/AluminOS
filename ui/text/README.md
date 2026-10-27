# Native text frontend controller

`aluminos-text` is `no_std + alloc`, forbids unsafe code and depends only on
native input and the existing system interaction service. It owns editable UTF-8
and display state, not an IME or clipboard. No renderer, transport, OS ABI or
architecture-specific code is involved.

## Frozen API and parent integration

```rust,ignore
let mut system = Interaction::new(); // ONE long-lived system focus owner
let mut input = TextInput::new();   // ONE per seat, across editors
let mut a = Editor::new(ClientId(1), String::new());
let mut b = Editor::new(ClientId(2), String::new());
input.focus(&mut system, None, Some(&mut a))?;
// For every native event in the complete InputSink batch, in order:
input.handle(&mut system, Some(&mut a), event)?;
// When desktop/window policy changes keyboard focus:
input.focus(&mut system, Some(&mut a), Some(&mut b))?;
let display = b.display(); // borrowed text, caret, anchor, selection, preedit
```

Public methods:

- `Editor::new(ClientId, String) -> Editor`; unique editor identities are supplied
  by the owner, not inferred from app or window IDs.
- `Editor::display() -> Display<'_>` and `session() -> Option<SessionId>`.
  `Display` exposes `text: &str`, `caret`, `anchor`, ordered `selection`, and
  optional `Preedit { text: &str, replacement: Range<usize> }`.
- `Editor::select(&mut Interaction, anchor, caret) -> Result<(), Error>` accepts
  UTF-8 byte offsets, validates both boundaries, then cancels before moving.
- `Editor::cancel` and `commit` take `&mut Interaction` and return the same result.
- `TextInput::new()`, `modifiers() -> interaction::Modifiers`.
- `TextInput::focus(&mut Interaction, previous: Option<&mut Editor>,
  next: Option<&mut Editor>) -> Result<(), Error>`.
- `TextInput::handle(&mut Interaction, Option<&mut Editor>, input::Event)
  -> Result<(), Error>`.
- Errors: `StaleSession`, `InvalidBoundary`, `Interaction(interaction::Error)`.

Feed modifier events even with no focused editor using `None`. Both sides of
Shift/Control/Alt/Meta are tracked independently; Caps Lock toggles on a fresh
press, not repeat. Repeat becomes a service Pressed event. Resynchronize resets
seat state (including the unknown Caps Lock state to off) and cancels focused
preedit without fabricating releases. No LED or lock-state reconciliation exists.
Pointer events are ignored. The scene owner resolves focus and scalar-aligned
hit-test positions, calls `select`, and renders the borrowed display.

Keep calls synchronous and ordered. `handle` consumes owned service edits before
returning; clipboard requests snapshot the actual document selection and invoke
the same system service immediately. No deferred actions, callbacks, or text
outcomes fabricated from scenario constants. Copy/cut without selection are
no-ops; unset paste returns the service error and preserves composition. Empty
clipboard text still has ordinary replacement semantics.

Pass the actual old editor to `focus` if it still exists. It clears that editor's
session/preedit even when the service has no cancellation payload. Reacquiring
the same editor uses `previous=None, next=Some(editor)`. Blur uses `next=None`.
Do not recreate/mix Interaction instances while editors retain sessions. If the
owner changes service focus directly, stale editor operations reject document
mutation and clear local preedit/session; untouched borrowed display state is not
automatically notified. Use this controller's focus method for immediate display
cleanup. Session tokens are routing identities, not security capabilities.

## Editing and limits

Ctrl+A selects all; Ctrl+C/X/V use service requests. Left/Right move one Unicode
scalar (or collapse selection), Shift extends, Home/End address document ends.
These navigation keys only operate without Control/Alt/Meta. Delete cancels
composition then deletes the selection or next scalar. Backspace is delegated to
the service so pending composition cancels before any document deletion.
Alt+apostrophe, then e, composes through the service as é. Enter/Tab commit pending
composition; submission, newline policy and traversal remain parent-owned and
must run after `handle` succeeds. `Ok(())` is not a consumed-event or text-changed
signal: inspect the original event and resulting display.

Offsets and deletion use Unicode scalar boundaries, not grapheme clusters:
combining sequences and emoji ZWJ sequences may be split. There is no bidi,
visual-line movement, word movement, undo, rich text, read-only mode, layout,
font, clipboard menu API, or C++ binding. Initial documents/pasted text can contain
arbitrary UTF-8; keyboard layout/composition remains the service's scoped US Latin
subset. The display's preedit replacement range tells a renderer what document
span composition would replace; preedit is never stored in document text.

See [ADR0040](../../adr/0040-native-text-frontend-controller.md) for evidence.

Ctrl+Space on a fresh Space press switches the system engine between Latin and
PinyinTest. Duplicate presses and repeat events do not toggle again. Switching
cancels pending composition through the existing Editor service operation. The
seat retains Space state even with no focused editor; resynchronization resets
it. Render the selected `Interaction::input_method()` so the user can see the
active mode. PinyinTest remains the explicitly bounded test engine, not a complete
pinyin dictionary or candidate UI.
