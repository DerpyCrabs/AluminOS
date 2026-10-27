# ADR-0029: System-owned text input and clipboard foundation

Status: component implemented and host-tested; runtime/frontend integration
pending, 2026-10-26. Scope: new `services/interaction/` and this ADR only.

## Decision

Keep focus, input-method state and the UTF-8 clipboard in one system-owned,
long-lived `Interaction`. Native frontends retain document/selection/edit
ownership and consume direct typed owned actions. Follow the existing
filesystem service's `no_std + alloc`, `forbid(unsafe_code)`, dependency-free
library pattern. No architecture cfg, hardware identifiers, serialized data,
protocol, daemon, POSIX abstraction, internal callback dispatcher or queue.

The frozen API and exact lifecycle are documented in
[the component contract](../services/interaction/README.md). `focus` creates a
fresh opaque `SessionId` for each acquisition, including re-focusing the same
client, and returns an old-session Cancel when needed. `key`, `commit`,
`cancel`, and `command` validate that session before changing state. Old
sessions cannot commit composition or access the focused clipboard. Tokens
are scoped to the issuing service instance, not cross-instance capabilities;
the owner must remain alive while they are in use. Generation exhaustion is
an explicit failure, never wrapping reuse.

`Edit { session, action }` owns Preedit/Commit/InsertText strings. Other actions
are Cancel, Backspace, DeleteSelection and ClipboardRequest. The driver supplies
native logical key labels and modifier snapshots; the system input method
performs US layout mapping and acute composition. Frontends display preedit and
apply edits, never duplicate the IME state machine. Repeated dead keys compose
a bounded sequence: commit the previous literal accent, then start new preedit.
Focus loss cancels rather than commits, and application must discard stale
commit/edit results. Old-session focus cancellation is the deliberate exception
so the old frontend can clear its transient display.

Copy/Cut consume the caller's owned current selection; Paste returns owned text.
The service cannot discover a selection or mutate a document. Cut stores text
and requests DeleteSelection; it does not falsely acknowledge a document edit.
The editor must own the current selection and apply results directly before
another edit, focus change or callback can intervene. If it cannot delete,
the result is a copy and the editor reports its own failure. Read-only policy,
selection ranges, Unicode deletion units, undo and composition anchors belong
to the native editor. Callbacks remain caller-controlled synchronous calls.

Clipboard `None` means unset; `Some("")` means explicit empty UTF-8 content.
Set moves ownership; paste copies into an independent owned result. Focus
changes retain clipboard text. Unset paste errors before touching preedit.
Copy preserves composition; cut and successful paste cancel it first.

## Limits and conditions for extension/removal

This is a small working US Latin layout, not a CJK IME. Supported printable
ASCII uses Shift and Caps Lock. Alt+apostrophe or DeadAcute begins `´` preedit;
acute plus a/e/i/o/u/y supports lower/uppercase accented letters, space accepts
the literal accent, unsupported pairs commit the literal pair. Backspace/Escape
cancel preedit; outside composition Backspace requests editor deletion.
Enter/Tab accept pending preedit before caller-owned submit/traversal handling.
Unhandled keys/chords produce no text; there is no success stub for unsupported
text composition. No arbitrary externally supplied preedit is accepted.

The bound is one accent, 2 preedit UTF-8 bytes, at most two returned actions
per call and at most 3 composed text bytes. Remove this Latin-only limit only
when a system-owned replacement supplies bounded preedit, candidate/lifecycle
semantics, layout selection and tests that preserve stale-focus rejection.
Do not move language input methods into individual applications to bypass it.

Clipboard storage and owned copies use the allocator's normal failure policy;
there is no total clipboard size budget, rich content, history or persistence.
Add an explicit resource policy when runtime workloads require one. The
single-owner direct-dispatch rule avoids a selection revision/transaction API;
if asynchronous editing is required, replace it with explicit checked selection
revisions and completion semantics before allowing delayed cut or composition
results. Never silently introduce an internal transport or queue.

The Rust API is not an FFI layout. Parent-owned native C++ bindings must map
these typed operations and owned UTF-8 values through an explicit native
ownership boundary. Remove the integration-pending status only after workspace
registration, actual driver/focus wiring and native frontend tests demonstrate
real input, composition cancellation, clipboard behavior and edit application.
This change does not claim the user can type into the running OS.

## Verification

Isolated Spark3 workspace:
`/home/crab/Projects/AluminOS-runs/interaction.3g47NBfb`, nightly-2026-10-26.
Only the remote workspace manifest registers the new crate; existing local
workspace/main/policy/UI/driver files remain outside this change.

Red first: the eight integration tests were uploaded against an empty safe
no_std crate and fail with missing API errors (`red.log`). Green: all eight
pass (`green.log`). They cover ordinary ASCII, modifiers/releases/backspace,
owned preedit and acute commit, explicit commit/cancel, literal fallback,
repeated dead keys, same-client refocus, blur, stale commit/key/clipboard
commands, clipboard unset/empty/Unicode snapshot ownership, copy/cut/paste
selection semantics, paste cancelling composition and shortcut requests.

Both `cargo build -p aluminos-interaction --lib --target aarch64-unknown-none`
and `--target x86_64-unknown-none` succeed remotely (`aarch64.log`, `x86_64.log`).
No local Rust build, QEMU, agent spawn, commit or existing-file modification.
These are host functional and freestanding crate-build results, not guest,
linked C++ frontend or hardware input acceptance evidence.
