# Native AnonymousBuffer backing (x86, Spark2)

This patch removes the palette's unsupported fd-allocation path on AluminOS.
It changes **only AnonymousBuffer.cpp** and replaces that one member in a copied
LibCore archive. The public header, object layout, upstream source tree, original
archives, LibGfx, LibWeb and browser adapters remain unchanged.

The closest platform implementation is AnonymousBufferWindows.cpp, which already
implements the declared `AnonymousBufferImpl::create(size_t)` overload. On
AluminOS that overload now owns actual page-aligned personality allocation:

- Reject zero size with EINVAL; validate the runtime PAGE_SIZE/sysconf result is
  positive, a power of two and at least pointer alignment.
- Reject sizes beyond PTRDIFF_MAX rounded down to that alignment with EOVERFLOW.
  Round up only after this check, allocate with real mlibc aligned_alloc, and
  zero the whole rounded allocation, including padding. Report ENOMEM on failure.
- Preserve logical `size()`. Copies share the mutable data through the existing
  RefPtr. Final release frees backing once; failure to allocate the implementation
  object frees the backing immediately. No map, descriptor or kernel API is added.
- `fd()` returns the existing invalid sentinel -1. Both fd-import entry points
  return ENOTSUP without acquiring or closing the caller's descriptor.

The refcount remains non-atomic, as before. Copy/release operations require an
owner thread or external synchronization. This is shared backing for direct calls,
not a new cross-process or unsynchronized concurrent mutation contract. Palette
copy-on-write still clones a genuine SystemTheme through the upstream code.
Existing AluminOS ShareableBitmap codecs are excluded; unsupported fd export is
not represented by a fabricated fd. No new serialization or IPC path is added.

## Validation and limits

Spark2 built the genuine x86 object using the existing AnonymousBuffer.cpp command
plus function/data sections. Its undefined symbols include aligned_alloc, memset,
free and sysconf, with no anon_create/mmap/munmap/close dependency. Header and
source pins, ELF header, object disassembly and all command/status logs are under
[evidence](evidence/summary.json).

A focused probe was compiled before changing the implementation. Strict link
recorded the missing `Core::AnonymousBufferImpl::create(unsigned long)` overload.
With the replacement archive that missing API disappears (74 to 73 unresolved
symbols in the focused probe; native services remain unresolved). This is a
**link-level red/green check, not an executed ownership test**. The first target
compile also rejected treating PAGE_SIZE as constexpr; the fixed code explicitly
validates its runtime value. That diagnostic is preserved as first-compile-red.log.

`ownership-probe.cpp` is compiled for x86 with the same genuine headers. It checks
zero/overflow/fd rejection, page alignment, zero contents, alias mutation,
remaining-owner lifetime and refcounts. Its separate palette function loads the
real `/res/themes/Default.ini`, checks Window/WindowText against the actual file,
and exercises Palette copy-on-write. Neither probe was executed: Spark2 is ARM,
no x86 user-mode runner is installed, and this task prohibits ARM tests and VMs.
Final-release and allocation-failure cleanup are inspected in source/object code;
there is no claimed runtime allocator failure-injection coverage.

Full browser strict link using this archive and the verified fine-section
libc/AK/ICU replacements still reports 98 unresolved symbols. Removing the broken
fd path repairs a semantic blocker; it does not reduce this browser link's symbol
set because other retained code still requires those services. Full browser
runtime, filesystem, thread and native service integration remain pending.

## Reproduce

Only Spark2, one compiler job, existing x86 inputs. First run the browser entry
`build.py --variant fine` to establish its pinned link inputs. Upload this folder
and run:

```sh
rsync -a toolchains/cxx/native-memory/ spark-2:Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/native-memory/
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/native-memory/build.py'
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/personality/libc/browser-entry/build.py --variant native-memory'
```

The native-memory build requires a fresh `build/x86_64-native-memory` directory
and fails if it already exists. Preserve/move an earlier owned run before rerunning;
never remove original engine archives. The recorded successful run already exists
there. No source bootstrap, CMake/ninja or engine rebuild is needed. Inputs are
checked against `inputs.lock.json`; patch application requires zero fuzz. The
build compares every member of old/new LibCore: only AnonymousBuffer.cpp.o differs.

New LibCore SHA256:
`e62e03c987969681b75078a1e913f078b1f27ae7255b14da573f53189b29037c`.
Original LibCore SHA256:
`b28b4a18e8fc341274d00099ddeea943d10ab3dd34fa16b471b371c2057b6c0b`.
The replacement archive stays on Spark2; focused objects and exact pins are saved
in this directory. Resource bytes are unchanged from the browser resource lock.
