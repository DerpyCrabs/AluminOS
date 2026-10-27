# ADR 0027: native browser bindings and system editing ownership

Status: archive implementation verified on both targets; runtime integration pending.
Date: 2026-10-26.

## Decision

Run one native CPU Ladybird engine component on one owner thread. Cross the
personality boundary with typed direct calls and owned callback captures,
never serialized LibIPC endpoints, helper processes, sockets or transferred
file descriptors. This does not change JavaScript structured clone: that web
algorithm still produces a value record. Transferable MessagePort state is an
owned in-process side list, including when stream transfers concatenate records.
Workers remain unavailable until a genuine native agent scheduler is integrated.

The declarations in
[`browser-v1.h`](../personality/libc/browser/include/aluminos/browser-v1.h)
reserve scheduling, typed request completions and immutable owned pixel frames.
Parent implements their Rust/native service glue. Enqueue alone is thread-safe
for ownership transfer from producer threads. All engine calls, completions,
capture destructors and frame releases execute on the engine owner thread.
Network work can happen elsewhere; it must enqueue an owned callback and cannot
touch JS/GC or non-atomic AK objects there. Network start borrows descriptors for
the call, requires backend copies and forbids inline completions. Cancellation
removes the request from the C++ registry before backend cancellation; stale
callbacks cannot reach the destroyed request. TLS/certificate failures must
remain failures. These are browser service bindings, separate from the 108
`runtime-v1` personality C FFI imports. Neither set licenses kernel POSIX APIs.

## Frozen system interaction mapping

The authoritative Rust contract is
[`services/interaction/README.md`](../services/interaction/README.md).
[`interaction-v1.h`](../personality/libc/browser/include/aluminos/interaction-v1.h)
reserves its direct C binding; parent owns implementation. Its numeric tags are
explicit C binding values, not Rust enum discriminants or Rust layout promises.
The same persistent system Interaction instance owns focus/session generation,
composition and clipboard. The frontend never implements its own IME.

Focus returns the new optional session and an owned cancellation batch addressed
to the **old** session. That cancellation clears old transient preedit even
though its token is stale; discard it if the old editor was destroyed. All
other document mutations require the current session. Generations never wrap
or get manufactured in C++. Every focus call, including refocusing the same
editor, obtains a new token from the system owner.

Unlike asynchronous networking, interaction is synchronous and non-reentrant:
call, apply the entire ordered result, release it, then process more input.
There is no event pumping, callback dispatch or queued edit batch between those
steps. Batch storage owns all its UTF-8 bytes until a single release callback;
no Rust `String`/`Vec` layout crosses FFI. Selection text transfers with its own
allocator release callback, consumed on errors too. Parent copies into Rust
ownership before releasing that selection. Returned batches must be released
once even when an editor disappears or an edit cannot be applied.

Preedit replaces a transient display, not DOM text. Commit clears that display
and replaces the saved composition anchor/selection. Cancel clears only the
display. InsertText uses the current selection/caret; Backspace uses the
editor's deletion/grapheme rules. Explicit caret or selection movement first
cancels composition and applies the result. The engine retains DOM, editability,
selection, undo and composition-anchor ownership.

Ctrl+C/X/V yield ClipboardRequest actions. Copy/Cut snapshot the **actual**
current selection into owned UTF-8 before calling command. Cut must apply the
returned DeleteSelection to exactly that selection before another event; failed
deletion is reported as an edit failure, and the clipboard then contains a copy.
Read-only editors do not issue Cut/Paste. Paste returns independently owned text;
unset clipboard fails without cancelling preedit, while explicit empty text
still has normal selection-replacement semantics. Copy leaves preedit intact.

Logical keys use unshifted US labels and explicit modifier bits, never hardware
scan codes. The current system implementation supports US Latin and dead acute;
there is no CJK claim. Enter/Tab can commit pending composition; after applying
the result the frontend handles submission/focus traversal with the original
event. Driver delivery, browser edit application and preedit painting remain
integration work; declarations are not evidence of runtime keyboard support.

## Evidence and limits

`toolchains/cxx/interaction-abi-check.sh` passed C and C++ declaration/layout
checks for both genuine AluminOS targets on Spark 2, using the pinned LLVM 19
and mlibc sysroots. The retained
[`interaction-abi.log`](../toolchains/cxx/evidence/native-browser/interaction-abi.log)
does not test Rust glue or editing behavior. No new source downloads were needed.

Full LibWeb (2,139 objects), the native LibWebView profile (eight objects) and
native Requests (two objects) now compile on Spark 2 for both targets. Strict
whole-archive links leave 108 personality imports plus four/nine native browser
imports, respectively, with no other unresolved symbols and no IPC symbols in
either browser archive. An isolated Linux host test verifies production task
capture move/destruction for cancellation and run-then-release; it is not target
execution. The first archive check and first strict link failures are retained.

`Engine.cpp` provides concrete VM/resource-loader/Page initialization;
`CoreLoop.cpp` bridges upstream deferred invocations and timers to the native
queue so compositor callbacks do not use a Unix wake pipe. The frontend retains
live backing stores and presents separate owned snapshots. System preedit/DOM
edit application remains to be connected with the parent's input integration.
Fonts/resources/palette and real native thread/TLS/startup services remain
mandatory. Optional fd notifiers/process signals have no native implementation;
the manager cannot silently accept them. See
[`BROWSER-NATIVE.md`](../personality/libc/BROWSER-NATIVE.md) for exact boundaries.

Only Spark 2 ran builds, with at most eight jobs. No target binary, QEMU or
runtime keyboard test ran. Imports remain unresolved until real parent adapters
are linked and exercised; these archives do not establish a running browser.
