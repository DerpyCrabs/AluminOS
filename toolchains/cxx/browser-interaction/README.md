# Native system Interaction derivative (x86)

This is a compiled derivative for parent selection, **not a booted input claim**.
The existing archives-quit.lock.json, quit-integration.lock.json, frozen entry
archive, resource bundle and root image inputs are unchanged. The current shared
NativeView/entry sources require this derivative; keep using the frozen entry
archive for the current image until selecting all derivative components together.

## Frozen parent boundary

The existing six service imports in interaction-v1.h are used unchanged: focus,
is_current, key, commit, cancel, command (prefix aluminos_browser_v1_interaction_).
Parent implements them with the one actual system Interaction/clipboard owner.
They are synchronous, owner-thread-only, and must not pump/dispatch callbacks.
No C++ IME, clipboard cache, fake HTTP, DOM-label fixture or JS injection is added.

New entry exports, all prefixed aluminos_browser_entry_v1_interaction_:

- `focus(uint32_t active)`: gate this window's participation in system Interaction.
  Deactivate BEFORE assigning system focus to another window; activate on return.
  It does not invent DOM focus. The single initial browser window starts active.
- `sync()`: reconcile actual focused DOM text control with system session ownership.
- `key(AluminosInteractionKeyEvent)`: call the system service and apply its owned
  batch synchronously. No scalar/dead-key translation table exists in C++.
- `command(uint32_t)`: Copy/Cut/Paste. Copy/Cut transfer an owned snapshot of the
  actual UTF-16 selection converted to UTF-8; Paste supplies no selection. Parent
  ALWAYS consumes the owned text, invoking its release callback even on error.
- `commit()` / `cancel()`: apply the system's literal commit/cancel result.
- `undo(uint32_t redo)`: native edit transaction undo/redo, with real beforeinput
  cancellation and LibWeb range edits/input notification.
- `snapshot(AluminosInteractionFrontendState*)`: owned transient preedit, real
  editor/session identity, UTF-16 selection offsets and optional caret geometry.

Key result 0 means consumed. PASSTHROUGH=10 means forward the original browser key
(e.g. Enter/Tab after a system composition commit). NO_EDITOR=11 and
UNSUPPORTED_EDITOR=14 identify the unsupported input destination; they are not
successful edits. BUSY=12 means pump queued native input then retry, never drop or
queue the returned edits. EDIT_REJECTED=13 includes cancelled beforeinput/stale
edit expectations; clipboard may already contain the copied selection after Cut.
INVALID_RESULT=15 reports malformed service data. Values 1..4 retain the system
status meanings. See entry.h and interaction-v1.h for exact prototypes.

Do not also send a consumed printable key through legacy entry_key, or it would
insert twice. Pointer selection gestures and legacy navigation keydowns cancel composition
before caret movement. Modifier releases, hover and wheel events preserve it. Ctrl+A selects the real control; Ctrl+Z/Y and Ctrl+Shift+Z use
native history, after system cancellation. Clipboard shortcuts come from the
system's ClipboardRequest actions. No browser shortcut reads a private clipboard.

Snapshot is x86 C-layout size 104, alignment 8: session offset 32, caret_x offset
48, owned preedit offset 72. The x86 compile-time ABI probe verifies these facts.
Caller releases snapshot.preedit exactly once, even when caret_valid is zero.
Refresh snapshot after input/pumping and frame presentation; clear the native
preedit overlay when composing/focused becomes zero or session identity changes.
The parent draws this transient text separately from the browser snapshot. It
must never insert it into the document. Geometry is view-relative device pixels
from the same fragment range algorithm as the engine's painted caret, with scroll
frame offsets. Missing layout, child frames and CSS-transformed caret ancestry
return caret_valid=0; no guessed rectangle is emitted. The overlay must respect
the view clip. Empty controls with no generated text fragment may lack geometry.

## Genuine engine behavior and deliberately narrow backport

Supported editors are actual textareas and text-editing inputs with an existing
text node. IDs come from DOM Node::unique_id, not page element labels/pointers.
Every refocus gets a fresh system generation. The focused flag is authoritative;
editor IDs and session fields are opaque, and zero is not an invalid editor ID. Read-only controls can Copy but not
Cut/Paste/edit. Contenteditable is explicitly unsupported by this first frontend.

Pinned FormAssociatedTextControlElement provides handle_insert, grapheme-aware
handle_delete, selection getters, selected_text_for_stringifier, set_range_text
and did_edit_text_node. These are the actual DOM editing paths used here.
Before each mutation a genuine cancellable beforeinput event is dispatched; the
control, mutability, session, revision, value and selection are rechecked after
page JS returns. Actual input notification follows the upstream control path
(including its existing 100 ms textarea input-event timer). The native text path
does not synthesize physical keydown/keypress or DOM CompositionEvents. It is the
explicit system-preedit/native-overlay contract, not a claim of complete web IME
compatibility or a CJK composer.

There is no composition or undo primitive in the inspected pinned text-control
path. Preedit therefore remains transient frontend state with an anchored value
and UTF-16 range. Commit replaces that unchanged range through LibWeb insertion;
selection/value movement invalidates the anchor instead of committing elsewhere.
A bounded 64-entry undo and 64-entry redo history stores native edit transactions
across actual controls. Restoration uses LibWeb range-edit/selection APIs,
historyUndo/historyRedo beforeinput and actual input notification. It refuses an
unexpected current value (e.g. unrelated JS or legacy editing). This is document
history, not a clipboard store; it does not claim whole-engine undo coverage.

The isolated LibWeb patch adds AluminOS-only notifications at actual document
focus transitions and text-control value/selection changes. They cancel old
preedit and invalidate the edit revision even when a script moves focus/selection
away and back within beforeinput. Old-session cancellation is applied to its old
transient display without an is_current rejection. Stale application batches stop
without mutating another control. Entry reentry is rejected; foreign edit/selection
owners are released by scope guards on all normal error paths. The editor and
history nodes are visited GC edges, not self-retaining permanent roots.

The same text-control object fixes a demonstrated upstream maxlength bug:
handle_insert subtracted the full existing length before deleting the selection,
which both undercounted replacement capacity and could underflow for oversized
script-set values. The derivative subtracts the bounded selection length and
saturates remaining capacity. No fake value assignment or event bypass is used.

## Build, pins and evidence

Only Spark2, x86, one compiler job. No local build/test, ARM, QEMU, agents, commits,
full-engine rebuild or unrelated runtime tests. Source inspection/probe compilation
are not claimed as executed editing behavior. Parent owns actual input/QMP and
screenshot acceptance using /browser's two real textareas.

Rebuilt exactly four archive members: Document.cpp.o and
FormAssociatedElement.cpp.o in LibWeb; NativeView.cpp.o and Engine.cpp.o in
LibWebView. Engine allocates NativeView, so its rebuild is mandatory after the
class layout change. The entry and tiny ABI probe also compile. Streaming member
hash comparison proves every other member unchanged. Original native-source is
unchanged; LibWeb modifications exist only in the derivative source overlay.

The strict --no-undefined --gc-sections inventory is **105**, the old 99 plus only
the six interaction imports. No success stubs or suppression. The complete
relocatable closure remains on Spark2. `evidence/import-delta.json` lists the
addition; all base-archive and resource pins remain unchanged.

Upload only the changed NativeView files, interaction header, entry files and this
recipe directory to their matching recipe paths on Spark2. Then:

```sh
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/browser-interaction/build.py'
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/browser-interaction/freeze.py'
```

Output: `~/Projects/AluminOS-cxx-entry/build/x86_64-browser-interaction/`.
Use `libaluminos-browser-interaction-entry.a` with this folder's derivative
liblagom-web.a and liblagom-webview.a and the remaining paths in archives.lock.json.
Inputs.lock.json and archives.lock.json reject changed source/archive bytes on
reproduction. The generated notification/maxlength patch is included here and
source hashes/command lines are in evidence. Reuse of a previously compiled
LibWeb overlay object is limited to unchanged recorded source pins; a fresh output
rebuilds all four members. The first target compile failures and final successful
statuses are retained. No behavioral execution is inferred from these passes.

## Combined rendered-input selection

`combine-render.py OUTPUT CURRENT_BROWSER_SOURCE` rebuilds NativeView, Engine and
the entry against the same header with the reviewed Visible/16ms timer and
Interaction code. Entry must be rebuilt: its optimized queue accessor embeds the
class layout. The first combined result at
`/tmp/aluminos-browser-interaction-render-01` incorrectly retained that object;
the real guest faulted on its first pointer enqueue (`+0xf8` versus `+0x100`).
Those archives and failures remain preserved.

The corrected result is `/tmp/aluminos-browser-input-layout-01`, permanently
copied to `~/Projects/AluminOS-cxx-entry/build/x86_64-browser-system-input-02/`.
Only two WebView members and entry.o are replaced. The Interaction LibWeb and
other members remain byte-identical. The compiled-offset regression fails for
the old entry and passes for the rebuilt entry; actual kernel link/layout passes.

`render.lock.json` is an additive selection over the unchanged quit closure. The
normal `browser-inputs.py` now requires exactly those three archive replacements,
matching base identities and source pins. It keeps group order, resource/bridge
identity and checks every copied byte. The original freeze passed on Spark2 at
`/tmp/aluminos-browser-system-input-frozen-01` with three focused provisioner tests;
that freeze did not establish C++ class-layout compatibility.
No rendered-input runtime success is inferred from provisioning.

## Preserved x86 source provenance (Goal1c, 2026-10-30)

The shared entry.cpp/entry.h gained ARM observation exports in commit2b7c17f;
the historical x86 archive/source lock deliberately stayed unchanged. The x86
freezer previously rejected that current-source mismatch before any build/boot.
Goal1c retains the original six-source `render.lock.json` and every archive hash.
`x86-sources.lock.json` explicitly selects the exact pre-change entry source/header
from commit94f5e9496266c43f575ee41f91c1a441252cb62d, with Git blob and SHA256
identities. Their deterministic fixtures are consumed by the freezer and its
executable tests. No browser object is recompiled or replaced, and the current
shared ARM entry files are unchanged.

The freezer verifies every selected byte against the original source hash.
Other source edits still fail. It records the actual selected fixture path in
`provenance.json`; it does not falsely label the newer shared file with an old
hash. Tests reject absent selection, mismatched hashes, mutated snapshots,
unknown sources and path escapes. Actual frozen archive copying remains
hash-checked before and after copying with read-only output files.
