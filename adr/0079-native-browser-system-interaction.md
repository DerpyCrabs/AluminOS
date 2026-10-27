# ADR 0079: Native Ladybird system Interaction frontend

Status: genuine x86 derivative compiled; parent runtime/input/render acceptance
pending. Date: 2026-10-27. Existing frozen browser/root/resource pins unchanged.

Use the one system Interaction service through the existing six synchronous
interaction-v1.h imports. Browser code supplies actual selection ownership and
applies ordered results immediately, on its owner thread, without queued edits,
C++ clipboard caching, per-app composition, POSIX or serialized IPC.

The additive entry API supplies window activation, actual DOM focus synchronization,
system keys, clipboard commands, commit/cancel, undo/redo and an owned transient
preedit/caret snapshot. Parent owns the Rust bridge, system clipboard/composer,
native overlay and physical input routing. Snapshot is 104 bytes on x86; the
compile-time ABI probe checks size/offsets. Parent deactivates this frontend before
handing system focus to another client, and releases all owned snapshots/selections.

Initial editor support is genuine textareas and text-editing inputs. IDs are DOM
unique node identities and sessions come from the system service. Read-only edits
are rejected. Contenteditable is explicitly unsupported. Preedit never enters DOM
content: it retains an unchanged value/selection anchor and is displayed by a
native overlay using real engine caret geometry. Missing geometry is explicit,
including unlaid-out empty controls, frames and CSS transforms; no invented caret.

Source facts from the pin: FormAssociatedTextControlElement has real insertion,
grapheme deletion, selection and range editing, but no composition or undo history.
EventHandler's existing input path dispatches beforeinput before control editing;
textarea did_edit_text_node uses its existing input-event timer. The native path
uses these genuine mechanisms and revalidates editor/session/value/selection plus
an edit revision after synchronous page handlers. It does not synthesize physical
keyboard or DOM CompositionEvents or claim general web IME compatibility.

A narrow isolated LibWeb patch notifies the adapter at actual document focus and
control value/selection changes, including a script moving away and back inside
beforeinput. Old-session cancellation clears transient display even when stale.
The patch also fixes demonstrated maxlength replacement subtraction/underflow in
the real insertion algorithm. No upstream source tree is overwritten.

Native edit history is bounded to 64 undo/64 redo transactions, traced as GC edges.
Undo/redo uses range edits, selection restoration, history beforeinput/input events
and expected-value checks. Unrelated script/legacy text mutations cause rejection;
this is not claimed as a universal engine undo manager. No permanent GC root cycle
or clipboard cache is introduced.

Spark2 x86 compilation rebuilt only Document.cpp.o, FormAssociatedElement.cpp.o,
NativeView.cpp.o and its allocating Engine.cpp.o, plus entry/ABI-probe objects.
Every other LibWeb/LibWebView member and every original archive remains identical.
Strict section-GC link retains exactly six new unresolved Interaction imports:
105 total versus the frozen 99. The parent must select the derivative entry and
both derivative archives together; the current shared entry source requires them.

No behavioral/runtime, ARM, QEMU, local build/test, agent or commit was performed.
Parent acceptance must exercise /browser's two empty textareas with actual input:
café through the system dead-acute composer, visible transient preedit without DOM
mutation, selection Copy/Cut/Paste, undo/redo, focus-change cancellation, and
beforeinput cancellation/selection changes. Screenshots and actual typed values
must verify behavior; compilation and source inspection are not substitutes.

Exact API/order, limitations, reproducible pins, patch, command logs and archive
preservation proof: [browser-interaction recipe](../toolchains/cxx/browser-interaction/README.md).
