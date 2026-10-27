# ADR 0064: Genuine x86 native browser frontend entry and retained closure

Status: implemented entry/archive; strict link and runtime integration remain red.
Date: 2026-10-27.

Extend the native C++ entry milestone with a separate genuine Ladybird consumer
in `personality/libc/browser-entry`. Preserve the parent's AK/URL activation and
all existing native adapters. Use the pinned full LibWeb and native LibWebView
archives on Spark2, compile only the new entry, and measure the actual retained
closure with section GC rather than rebuilding the engine or suppressing imports.

The frozen C API initializes real resources, fonts, palette and engine, roots the
native view with GC::Root, submits a supplied HTTPS URL, and exposes owner-thread
navigation, resize, bounded input and dispatch, status and close. NativeView
continues to render with the existing CPU path and deliver immutable snapshots
through native present. HTTP completion exports are explicit link roots.

Resource inputs are concrete and hashed: pinned Base/res, twelve Liberation
fonts, fontconfig configuration and license files. The staged bundle has 77 files
and 6,562,808 bytes. FontPlugin's real generic-font requirements make the upstream
SerenitySans/NotoEmoji-only bundle insufficient. Resources use native filesystem
and mapping services; no embedded fake content or rendering is introduced.

First runtime API blocker: the real system theme loader allocates a Core
AnonymousBuffer, whose anon_create implementation has no AluminOS branch. The
entry preserves and reports the palette failure; the parent must coordinate a
real native-memory adapter change. This cannot be fixed by exporting more libc
names alone. No existing adapter was changed in this scope.

Spark2 x86 compilation passed. Strict static link with --gc-sections and
--no-undefined exited 1 with 118 symbols: nine browser imports, all 108 libc
service imports, and aluminos_libc_executable_path. 5,189 members retain sections,
including 174 libc members. Coarse glue/sysdeps .text sections retain all libc
service references. This inventory is not proof each operation executes, nor
permission to add success stubs. Genuine rendering threads, TLS, stack bounds,
filesystem mappings and synchronization remain required. The existing 24-export
AK/URL closure is insufficient for these exact browser archives.

The inspected JS/GC pointer encoding masks to 48 bits and sign-extends bit 47 on
x86 extraction. It does not alone establish a low-VA-only requirement. Whole
engine allocator/GC execution remains unverified; arbitrary 57-bit addresses
must not be assumed safe. No new address space or kernel POSIX API is introduced.

See [the entry README](../personality/libc/browser-entry/README.md),
[frozen API](../personality/libc/browser-entry/entry.h), and
[strict evidence](../personality/libc/browser-entry/evidence/summary.json) for
bounds, lifetime rules, reproducible pinned manifests, exact unresolved symbols,
source excerpts and retained section/extraction maps. No VM, boot, network,
paint or input execution claim is made; runtime was outside this task's scope.

## Native-memory continuation, 2026-10-27

The parent reports real x86 AK/URL execution (ctor 8, TLS 572, entry 0, returned
true) with the 24-export runtime. This continuation neither reruns that harness
nor treats it as full browser execution.

Relinked the genuine browser using the already verified fine-section libc.a,
liblagom-ak.a and libicuuc.a from x86_64-native-entry-sections-04, with their exact
SHA256 pins checked. The strict section-GC inventory falls from 118 to **98**:
nine browser imports, 88 libc service imports, and executable-path. No broad
rebuild or unresolved-symbol suppression. A source comparison accounts for all
24 currently declared runtime exports; 64 additional libc service names plus
executable-path and nine browser imports remain outside that export set.

Implemented an AluminOS-only AnonymousBuffer.cpp patch using real personality
aligned_alloc/free, checked page rounding and full zero initialization. Existing
RefPtr ownership shares mutable backing and releases it on final owner drop.
Implementation-object allocation failure frees its backing. Zero size, overflow
and invalid page geometry fail truthfully; fd import is ENOTSUP and consumes no
fd. The existing fd() sentinel remains -1. Refcount operations remain owner-thread
or externally synchronized; no new concurrent mutation or IPC contract is implied.
The header/layout is unchanged, so only one LibCore member needs rebuilding.

The original source/archives are preserved. Every old/new LibCore member was
compared; only AnonymousBuffer.cpp.o differs. Palette loading and copy-on-write
continue through the real upstream theme and palette implementations. No dummy
theme, fabricated fd, memfd, socket, kernel POSIX service or browser rewrite.

Focused x86 probe compilation and link-level red/green evidence are recorded:
original archive lacks AnonymousBufferImpl::create(size_t); replacement resolves
that API. The first compile exposed non-constexpr PAGE_SIZE; its runtime value is
now validated. The object calls aligned_alloc/memset/free/sysconf and has no
anon_create/mmap/munmap/close dependency. Ownership, zeroing, refcount, alias
lifetime and genuine-theme copy-on-write probes are compiled but not executed.
Spark2 is ARM with no x86 user-mode runner installed; no ARM test or VM was used.
Source/object inspection is not mislabeled as executed release/failure testing.

The final browser inventory remains 98 after the memory fix: other retained code
still requires the same imports. This repairs the allocation logic blocker,
not the missing native filesystem/thread/service implementations. The pinned
77-file resource bundle remains unchanged. New exact archive and combined pin
manifests, strict maps and uncovered-export lists are under browser-entry; the
patch, targeted recipe, original preservation proof and focused evidence are
under [toolchains/cxx/native-memory](../toolchains/cxx/native-memory/README.md).

Coordination note: parent subsequently reports a safe USTAR resource parser (four
checks and x86 compile passing) and backend import of the actual 77-file bundle
as 93 objects within capacity 128. Largest file is 1,997,612 bytes. These are
parent-provided results, not rerun here. Queue quit/nested-spin changes are owned
elsewhere. This patch changes no CoreLoop, EventLoop or browser-v1.h code; the
98-symbol inventory is explicitly for the pre-revision queue archive/ABI and
requires a new pinned relink once the parent's queue patch is delivered/rebuilt.

## Returning-quit adapter integration

Applied the reviewed ADR0065 proposal to shared CoreLoop.cpp, EventLoop.cpp and
browser-v1.h. The native source layer has exact before/after pins and is integrated
at browser-prepare.py's adapter copy boundary. The existing native-bindings CMake
selection is unchanged. Ordinary Web quit preserves Core pending-job cancellation
and returns after requesting permanent queue quit; Core loops observe that flag
and return normally. Interrupted Web spin_until remains an explicit terminal
unsupported boundary before predicate evaluation, with no fake goal completion.
The bounded frontend pump also stops on quit and returns its existing STATE code.

Spark2 rebuilt only CoreLoop.cpp.o and EventLoop.cpp.o into a copied LibWebView.
All other members, original archives and original native-source bytes were
verified unchanged. Objects import the owner-only uint32_t quit query and no
exit/_exit/quick_exit/pthread_exit. Shared C header signatures/layouts are otherwise
unchanged. No queue Rust tests, full-engine build, ARM test or VM was run.

Final pinned browser closure uses that LibWebView plus the native-memory LibCore
and fine-section libc/AK/ICU replacements. Strict section-GC link exits 1 with
99 unresolved symbols: exactly the previous 98 plus quit_requested. All seven
queue exports occur in the retained imports; ten browser imports total, with
88 libc service imports and executable-path. Old pins/evidence remain preserved.
See browser-entry/archives-quit.lock.json, quit-integration.lock.json and
browser-entry/evidence/quit; source layer and archive preservation proof are in
toolchains/cxx/browser-quit. Parent retains final review, native hooks, producer
shutdown/final retirement ordering and full browser integration responsibility.
