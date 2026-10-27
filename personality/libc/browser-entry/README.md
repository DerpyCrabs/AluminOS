# Genuine native browser entry (x86)

## Returning quit integration (current)

The revised queue contract is now compiled into a copied LibWebView archive.
Only CoreLoop.cpp.o and EventLoop.cpp.o changed. Ordinary quit/exec/pump return
for caller-owned teardown; interrupted Web spin_until retains an explicit fatal
unsupported boundary before predicate evaluation. The browser-entry bounded pump
stops on quit and returns the existing STATE status; it does not restart or tear
down the component. After stopping producers, parent must perform final owner
retirement while capture dependencies remain alive. A zero-count pump does not
drain. See [the exact source layer](../../../toolchains/cxx/browser-quit/README.md)
and [BROWSER-NATIVE](../BROWSER-NATIVE.md) for the full contract.

Current reproduction: `python3 build.py --variant quit` on Spark2 after the
targeted browser-quit build. This selects the new native-memory LibCore, exact
fine-section libc/AK/ICU, and revised LibWebView. Archive hashes are frozen in
archives-quit.lock.json; quit-integration.lock.json binds the layer and resource
pins. The 77-file resource bundle is unchanged. Earlier modes/pins/evidence remain
historical snapshots; use the explicit quit variant for the current source.

Final strict inventory: **99 unresolved symbols**, exactly the previous 98 plus
`aluminos_browser_v1_quit_requested`. All seven queue/owner exports appear in the
actual C++ retained import inventory, alongside request_start, request_cancel and
present: ten browser imports total. The other 89 are 88 libc service imports and
executable-path. Evidence is under evidence/quit, including queue-contract.json,
import-delta.json, strict logs and retained maps. Rust queue tests were not rerun;
no browser runtime/VM execution is claimed by this compile/link result.

## Native-memory continuation (preserved baseline)

The verified fine-section libc/AK/ICU replacements reduce the actual browser
inventory from **118 to 98 unresolved symbols**. The new native AnonymousBuffer
patch removes the palette's unsupported fd-allocation path, using checked,
zeroed, page-aligned personality allocation with genuine shared ownership.
Only AnonymousBuffer.cpp.o was rebuilt into a copied LibCore archive. Original
sources/archives are preserved. See [the targeted recipe](../../../toolchains/cxx/native-memory/README.md).

Use `build.py --variant fine` for the before-memory inventory, and
`build.py --variant native-memory` for the new LibCore closure. Both use the exact
three verified `x86_64-native-entry-sections-04` archive hashes; new complete pins
are `archives-fine.lock.json` and `archives-native-memory.lock.json`. The resource
bundle is unchanged and remains frozen by resources.lock.json; combined pin-file
hashes are in native-memory-integration.lock.json.

The resulting strict link still exits 1 with 98 unresolved symbols: nine browser
imports, 88 libc service imports and executable-path. All 24 currently declared
runtime exports occur in that set; the source-level uncovered delta is 64 further
libc service names plus executable-path and nine browser imports. This comparison
does not link the runtime or claim all required semantics are implemented.
See evidence/native-memory/runtime-export-delta.json and undefined.txt.

The actual object has no anon_create/mmap/munmap/close dependency. Its genuine
allocator calls and zeroing/free paths are visible in the saved x86 disassembly.
The ownership/palette probes compile; the focused link no longer lacks the native
create(size_t) API. No probe execution, VM or full-browser runtime is claimed.
The parent's reported successful AK/URL guest run does not establish browser
execution. Historical initial evidence below is preserved for comparison.

This compiles the real pinned Ladybird entry and measures its retained link
closure. **No executable/boot/render/navigation success is claimed.** The strict
link is deliberately red: 118 unresolved native service symbols. There are no
success stubs, HTTP emulation, substitute renderer, or host runtime links.

The frozen frontend contract is [entry.h](entry.h). Startup installs the real
filesystem resource provider, real PathFontProvider and fontconfig configuration,
loads the real system palette, calls `initialize_engine`, retains its genuine
`GC::Root<NativeView>`, and submits the supplied HTTPS URL to `Page::load`.
NativeView's existing CPU rendering/present path is retained, including its
immutable owned BGRA snapshot. No existing adapter was modified.

All calls are on the engine owner, outside callbacks. Native libc, initial TLS,
IFUNC resolution and constructors must already work. One startup attempt and one
view per component lifetime. Width/height are 1..8192; URLs are UTF-8 and 1..8192
bytes; input queue holds at most 256 entries. Pump accepts 0..64 dispatches, but
`dispatch_one` can wait: this bounds callback count, not elapsed time. Parent can
use its own event pump instead. `close` drops the root after view teardown; it
neither joins the renderer nor shuts down the VM/native services. Pending tasks
and frames still require their ownership protocol.

Key codes are the checked enumerators of the pinned upstream KeyCode header
(hash in evidence); modifier/button/kind mappings are documented in entry.h.
Input follows the genuine event queue and schedules the Web event loop. No IME,
clipboard, preedit or browser chrome is added. Status reports startup/resource
failures and NativeView's asynchronous `on_error`; OK means submission, not an
HTTP response, load completion or paint acknowledgement.

## Initial red boundary (now repaired by the native-memory variant)

`Gfx::load_system_theme` needs `AnonymousBuffer::create_with_size`, which calls
`Core::System::anon_create`. That pinned function has **no AluminOS branch**:
its local fd remains -1. Thus the original archive could not initialize its palette,
even after unresolved imports are supplied. The exact numbered source excerpts
are in [source-api-evidence.txt](evidence/source-api-evidence.txt). A real native
anonymous-memory implementation coordinated with the parent is required. The continuation above replaces only the native AnonymousBuffer implementation;
the original evidence remains preserved.

`FontPlugin(false, ...)` additionally requires a real monospace font. The
upstream bundled SerenitySans and NotoEmoji alone do not satisfy its generic
fallback lists. The concrete resource bundle contains all 62 pinned Base/res
files, twelve installed Liberation fonts, two license files and fonts.conf:
77 files / 6,562,808 bytes. The fontconfig configuration explicitly points to
`/res/fonts` and maps the five generic families to real Liberation families.
The entry validates the three primary families before engine initialization.
Fontconfig and resource loading still use real native filesystem services.
UA stylesheets are compiled into LibWeb, not invented `/res/html.css` files.
No general font coverage, CJK or color emoji completeness is claimed.

## Reproduce on Spark2 only

Pinned upstream: Ladybird `197c851802f23cf956800d8dfe5083e18a424490`, existing
patched native source, LLVM 19.1.1 and existing x86 sysroot. Archive byte hashes
are frozen in [archives.lock.json](archives.lock.json); resource byte hashes and
destinations are frozen in [resources.lock.json](resources.lock.json). Existing
Spark2 Liberation fonts are additional resource inputs (no downloads), with
Ubuntu's installed `fonts-liberation` copyright file included. The source/API
hashes and compiler/linker hashes are recorded under evidence.

From the repository root, transfer only this directory:

```sh
rsync -a personality/libc/browser-entry/ spark-2:Projects/AluminOS-cxx-entry/recipe/personality/libc/browser-entry/
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/personality/libc/browser-entry/resources.py'
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/personality/libc/browser-entry/build.py'
```

Both scripts enforce Spark2 hostname. Build compiles only entry.cpp with the
closest existing Engine.cpp command plus function/data sections, then links
existing archives serially. No CMake/ninja, full-engine rebuild, VM, ARM, local
test or subagent is involved. Changed pinned archives/resources fail closed.
Resource staging creates `build/x86_64-browser-entry/resources.tar`, SHA256
`113fa361647b353fddf55648e16510b2cadc6208c7e02634278efe2299edf7ed`.
The parent must mount the staged `/res` through native filesystem/mapping
services; this recipe does not install it into a running system.

Output stays in Spark2 `~/Projects/AluminOS-cxx-entry/build/x86_64-browser-entry`.
`libaluminos-browser-entry.a` is copied here under evidence. The approximately
207 MB relocatable `browser-closure.o` stays on Spark2. It preserves undefined
imports and is not an executable. `image.ld` is a diagnostic high-half layout,
not the parent's production linker/TLS/IFUNC startup integration.

## Retained closure and integration requirements

Both links use `--gc-sections`, explicit entry/response/lifecycle roots and
archive groups, without `--whole-archive` or undefined-symbol suppression.
The final static link uses `--no-undefined --error-limit=0` and exits 1.
5,189 archive members retain sections; 174 are from libc. Compressed full maps,
extraction reasons and retained-section records make the closure inspectable.

The exact unresolved inventory is [undefined.txt](evidence/undefined.txt):

- Nine browser imports: assert_owner_thread, enqueue, enqueue_after, cancel_task,
  dispatch_one, request_quit, request_start, request_cancel and present (all with
  `aluminos_browser_v1_` prefix). The three exported response functions are roots.
- All 108 `aluminos_libc_v1_*` imports plus `aluminos_libc_executable_path`.
  `sysdeps_aluminos_glue.cpp.o` and `sysdeps_aluminos_sysdeps.cpp.o` retain
  monolithic `.text`, as do many libc members. Section GC cannot discard
  individual functions within those sections. This is the exact **link**
  requirement of these archives, not evidence every operation runs on startup.
- No other unresolved symbols in the strict layout. The relocatable inventory
  additionally has `__dso_handle`, supplied as image identity by image.ld.

The parent's 24-export AK/URL activation does not satisfy this closure. Real
browser execution requires more than export names: file open/stat/read/seek,
directory enumeration, file mappings, native memory allocation/protection,
clock/entropy, and real thread/TLS/stack/atomic synchronization. Retained libc
includes pthread and internal thread code; RenderingThread.cpp actually starts
a `Threading::Thread` named Renderer. Clone, PrepareStack, AllocateTcb, TcbSet,
ThreadExit, FutexWait/Wake and GetCurrentStackInfo must have genuine semantics.
GC conservatively scans the native stack and saved registers; stack bounds must
be accurate. Retained socket/process-related imports caused by coarse sections
must not be turned into success stubs or interpreted as a native HTTP bypass.

Address evidence is narrower than a claim that low VA is mandatory: the pinned
JS Value stores low 48 pointer bits and x86 NanBoxedValue explicitly sign-extends
bit 47 on extraction. Canonical high-half pointers are represented by that code.
This inspection therefore does **not** establish a low-VA-only requirement or
prove the entire engine safe at high VA. Native allocations must obey canonical
48-bit pointer semantics, alignment and GC scan rules; runtime allocator/GC
validation remains pending. Nothing here establishes support for arbitrary
57-bit addresses or introduces a user address space.
