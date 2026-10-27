# System text input and clipboard

`aluminos-interaction` is a dependency-free `no_std + alloc` library with
`#![forbid(unsafe_code)]`. One long-lived `Interaction` belongs to the system
focus owner. The system owns the input method; frontends display preedit and
apply editing actions. No per-application IME, transport, daemon, protocol,
POSIX interface, architecture conditional, hardware access or internal queue.
Requires the system allocator; allocation failure follows its normal policy.

## Frozen minimal typed contract

```rust,ignore
Interaction::new() -> Interaction
Interaction::input_method(&self) -> InputMethod
Interaction::set_input_method(&mut self, SessionId, InputMethod) -> Result<Vec<Edit>, Error>
Interaction::focus(&mut self, Option<ClientId>) -> Result<FocusChange, Error>
Interaction::is_current(&self, SessionId) -> bool
Interaction::key(&mut self, SessionId, KeyEvent) -> Result<Vec<Edit>, Error>
Interaction::commit(&mut self, SessionId) -> Result<Vec<Edit>, Error>
Interaction::cancel(&mut self, SessionId) -> Result<Vec<Edit>, Error>
Interaction::command(&mut self, SessionId, ClipboardCommand)
    -> Result<Vec<Edit>, Error>
```

- `ClientId(pub u64)` is the caller's editor identity, not necessarily an app.
- `SessionId` is opaque, Copy, with `client()` and `generation()` getters.
  Every `focus(Some(client))` mints a fresh generation, even for the same client.
  `focus(None)` blurs. Tokens belong to their issuing service instance; they
  are routing identities, not security capabilities. Do not recreate the
  service while tokens/actions remain live or mix different service instances.
- `FocusChange { session: Option<SessionId>, cancelled: Option<Edit> }`
  describes the new focus and cancellation addressed to the OLD session.
  No commit occurs on focus change. Generation exhaustion returns an error
  without changing state; tokens never wrap.
- `KeyEvent { key: Key, state: KeyState, modifiers: Modifiers }` uses native
  logical keys translated by the driver. No evdev, HID, scan-code or QEMU
  numbers enter this interface. `KeyState` is `Pressed | Released`; repeats
  are repeated Pressed calls. Releases produce no actions.
- `Key` is `Us(char) | DeadAcute | Backspace | Escape | Enter | Tab | Other`.
  `Us` takes the unshifted US key label (lowercase letters, digits,
  unshifted punctuation or space). The service applies `shift` and
  `caps_lock` (XOR for letters). Other modifiers are `control`, `alt`, `meta`.
  Uppercase/shifted/non-ASCII labels are rejected as `InvalidUsKey`.
- `Edit { session: SessionId, action: Action }` owns every text payload.
  Actions are `Preedit(String)`, `Commit(String)`, `Cancel`,
  `InsertText(String)`, `Backspace`, `DeleteSelection`, and
  `ClipboardRequest(ClipboardRequest)`; requests are `Copy | Cut | Paste`.
- `ClipboardCommand` is `Copy { selection: String }`,
  `Cut { selection: String }`, or `Paste`.
- Errors are `StaleSession`, `SessionExhausted`, `InvalidUsKey`, and
  `ClipboardUnset`. Idle commit/cancel and unhandled keys return an empty
  action list, not an assertion that document text changed.

The Rust interface is the integration contract, **not a C ABI**. Native C++
frontend glue remains parent-owned: translate these typed operations and owned
UTF-8 values through the project's native binding, without exposing Rust
`String`/`Vec` layout across FFI or adding serialized messages. No generated
binding, external dependency, callback or frontend implementation is included.

## Dispatch and editing ownership

Call and apply results directly, in order, under the caller's focus/editor
ownership. Do not queue edits or interleave selection changes, another key,
focus changes or reentrant callbacks between the call and its result handling.
The service holds no editor pointers or callbacks; all callback dispatch stays
with the caller. Check `is_current(edit.session)` before document mutation if
control could have yielded. The focus-change `cancelled` edit is deliberately
addressed to the old frontend and must clear its transient preedit even though
it is no longer current. If that frontend was destroyed, discard the cancel.

`Preedit` replaces a transient display, never document text. The editor retains
its composition anchor/selection. `Commit` clears preedit and replaces that
anchor/selection with its owned text. `Cancel` only clears preedit. `InsertText`
replaces the current selection or inserts at its caret. `Backspace` requests
selection deletion or deletion of the preceding editor-defined unit (the editor
owns Unicode/grapheme boundaries). Neither this service nor its clipboard owns
the document, caret, selection, undo stack or editability policy. Explicit caret
or selection movement must first call `cancel` and apply its result.

Ctrl+C/X/V emit requests; they do not read document text. The caller snapshots
its actual current selection into an owned String and calls `command` for
copy/cut, or calls Paste. Copy preserves preedit. Cut and successful Paste
cancel preedit first. Cut stores the supplied text and returns DeleteSelection;
the caller must delete exactly that supplied selection before processing more
input. This is a mutation request, not an acknowledgement or transactional cut.
If applying deletion fails, the clipboard contains a copy and the caller must
report its edit failure. Read-only editors must not issue Cut/Paste. Empty
selection text is explicit and permitted; whether to issue a command without
a selection belongs to the caller.

## Implemented layout and lifecycle

US printable ASCII includes all letters, digits and punctuation with Shift and
Caps Lock. `DeadAcute`, or Alt+unshifted apostrophe, starts preedit `´`.
Acute plus a/e/i/o/u/y (or their uppercase forms) commits the accented letter;
acute plus space commits a literal accent; unsupported pairs commit the accent
and the typed character literally. A repeated dead key commits the previous
accent and starts a new one. Escape or Backspace during preedit cancels it;
Backspace outside preedit requests ordinary deletion. Explicit `commit` accepts
the literal accent; explicit `cancel` discards it. Enter/Tab accept pending
composition; the frontend then handles submission/focus traversal using the
original event. Other keys and unsupported modifier chords produce no action.

Latin preedit has at most 2 UTF-8 bytes. The optional `InputMethod::PinyinTest`
engine retains at most 32 ASCII spelling bytes; every key result still has at
most two actions. Clipboard payloads and paste allocations are not size-bounded.
This is not a general Chinese IME, candidate UI or arbitrary preedit API.

### System pinyin test engine (ADR0088)

The system focus owner selects `Latin` (the default) or `PinyinTest` by calling
`set_input_method` with the current session. A change cancels pending composition
and returns that owned cancellation for immediate delivery; selecting the same
engine does nothing. A stale session cannot change the engine. Selection persists
across focus changes, while pending spelling is cancelled at the old editor.
The editor owns no dictionary. `ui/text::Editor::set_input_method` synchronously
applies this service result; a future shell selector can use the same contract.
No keyboard shortcut or C ABI extension is introduced here.

Lowercase letters create ASCII preedit. Space accepts and consumes the separator;
Enter/Tab and explicit `commit` also accept. The finite dictionary is:
`ni → 你`, `hao → 好`, `nihao → 你好`, `zhong → 中`, `guo → 国`,
`zhongguo → 中国`, `wo → 我`, `shi → 是`, `xiexie → 谢谢`.
Unknown spellings commit literally. Punctuation, digits and uppercase letters
accept the pending spelling then insert their literal value. On a 33rd lowercase
letter the 32-byte spelling commits first and a fresh preedit begins; input is
never silently truncated. Shift/Caps Lock retain the existing US semantics.

Backspace shortens preedit and cancels it when empty; otherwise it remains an
ordinary editor deletion. Escape, mode changes, focus changes, Cut and successful
Paste cancel preedit through the existing rules. Unset Paste preserves it.
Ctrl+C/X/V remain system clipboard requests and other modifier chords remain
unhandled. Latin dead-acute input does not activate a second engine in pinyin mode.

The x86 native-service/editor tests prove UTF-8 edits and clipboard ownership.
CJK font fallback, a shell selector, browser/terminal guest presentation and
physical-input acceptance are still required. The default browser remains Latin.

`Clipboard` is also available independently via `new`, `set(String)`,
`paste() -> Option<String>`, and `clear()`. Set consumes owned UTF-8 text;
paste clones to an independently owned value. `None` is unset, `Some("")` is
explicit empty content. The focused service's clipboard is private; stale
commands cannot read or overwrite it. Unset Paste fails without cancelling
preedit; empty Paste emits InsertText("") with ordinary selection semantics.

## Historical initial verification and integration

All Rust commands run only on Spark3, in isolated remote workspace
`/home/crab/Projects/AluminOS-runs/interaction.3g47NBfb`, nightly-2026-10-26.
Its root manifest lists only `services/interaction`; the local workspace was
not edited. Tests were uploaded before implementation: `red.log` records
missing public API errors from the empty library. The implemented library
passes all eight tests (`green.log`) covering composition, focus invalidation,
ASCII/modifiers, clipboard ownership/empty/unset, shortcuts and caller-owned cut.

```sh
cargo +nightly-2026-10-26 test -p aluminos-interaction
cargo +nightly-2026-10-26 build -p aluminos-interaction --lib --target aarch64-unknown-none
cargo +nightly-2026-10-26 build -p aluminos-interaction --lib --target x86_64-unknown-none
```

Both freestanding library builds pass (`aarch64.log`, `x86_64.log`). They prove
crate portability, not runtime input or linked frontend operation. Parent must
register the crate in the workspace, retain the system owner, connect real
native driver keys and focus, and bind/test the native browser frontend. No
QEMU, local build, commit or other source-path edit was performed for this task.
There is no claim that the user can type into the running OS yet.

Current pinyin evidence is in [tests/pinyin](../../tests/pinyin/README.md).
The historical both-target commands above were not repeated; current target
work is x86-only. The later browser Latin runtime evidence is tracked in ROADMAP.
