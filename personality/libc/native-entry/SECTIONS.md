# Targeted section rebuild: runtime handoff

The actual original AK String + URL entry now has a measured **24-import**
strict closure, down from 108. The link still exits **1**. There is no executable,
boot, target execution or backend success claim. This is the smallest measured
set in this investigation for the retained roots and unchanged source semantics;
it is not a proof of a globally minimal source-level call graph.

All builds and object inspections ran serially on Spark2 (`spark-a862`), targeting
x86-64 only. No local build/test, guest, additional agent, kernel edit, source
replacement, symbol deletion, fake provider, or undefined-symbol suppression was
used. The original entry archive, sysroot, engine archives and previous evidence
remain intact. Only 18 translation units were recompiled in the final run:
14 libc/personality, three AK, one ICU. Every compile retained the original flags
and added `-ffunction-sections -fdata-sections`, redirecting object/dependency
outputs. No configure, ninja, full make or broad engine rebuild was run.

## Exact retained imports

Each name below has prefix `aluminos_libc_v1_`:

```text
AnonAllocate AnonFree ClockGet Close Dup2 FdToPath Fini
FutexTid FutexWait FutexWake GetEntropy GetPid Isatty
LibcLog LibcPanic Open Read Seek Startup Stat
ThreadExit ThreadGetname Write Yield
```

The authoritative sorted list is [after-undefined.txt](evidence/sections-x86_64/04/after-undefined.txt).
[after.log](evidence/sections-x86_64/04/after.log) records real referring symbols;
[after.map](evidence/sections-x86_64/04/after.map) retains 141 members.
There are no other unresolved symbols. The same five roots, original entry,
link script, static archive group, `--gc-sections`, `--no-undefined` and unlimited
error reporting are used in both [before](evidence/sections-x86_64/04/before.command.json)
and [after](evidence/sections-x86_64/04/after.command.json).

`VmMap`, `VmProtect`, `VmUnmap`, `TcbSet`, `AllocateTcb`, `PrepareStack`, `Clone`,
and `GetCurrentStackInfo` are **not** link imports of this closure. This does not
supply initial TCB/TLS/FS installation or validate native threading. A larger
LibJS/Web image can retain those services again.

## Why these services still survive

The final retained relocation inventory is
[retained-relocations.json.gz](evidence/sections-x86_64/04/retained-relocations.json.gz).
It filters by sections present in the actual strict map, not just archive
extraction. Raw per-object sections, symbols and relocations are in
[inspection-logs.tar.gz](evidence/sections-x86_64/04/inspection-logs.tar.gz).
The inventory includes remaining coarse sections; no claim that every function
in those sections executes on the fixed input is made.

- The real allocator uses `AnonAllocate/AnonFree` and futex identity/wait/wake.
  It is not connected to the parent's heap by this rebuild.
- `LibcLog/LibcPanic` remain real diagnostic/fatal paths. AK formatting retains
  `vdbg`, including PID, thread name and monotonic-clock queries; splitting
  Format does not remove these references. Entropy remains for AK randomness.
- The retained `fd_file` vtable points to `reopen`, read/write/seek, close and
  type/buffer-mode methods. Thus even sectioned libc retains `Dup2`, `FdToPath`,
  `Open`, `Read`, `Write`, `Close`, `Seek`, `Stat` and `Isatty`.
- `std::__call_once` and C++ guard acquisition retain condition-variable waits.
  `thread_cond_timedwait` retains cancellation via `__mlibc_do_cancel`, then
  `thread_exit` and the `ThreadExit` import. This survives sectioning of both
  pthread and internal threads; it is not evidence the entry creates a thread.
- Fly-string locking retains scheduler yield. Startup is explicitly rooted;
  the real destruction path retains `Fini`.

## Runtime obligations after narrowing

The existing [runtime ABI](../RUNTIME-ABI.md), [runtime signatures](../include/aluminos/runtime-v1.h)
and [startup signatures](../include/aluminos/startup-v1.h) remain normative.
The parent can implement the 24 typed personality boundaries without carrying
forward the old 108-import packaging obligation for this exact probe.

Supply owned, page-aligned, zeroed memory to `AnonAllocate`, and correctly paired
`AnonFree` with the real size/ownership contract. Early allocation and logging
must work before libc constructors and must not recurse into uninitialized libc.
A 40 MiB parent heap or Frames/Pages access does not alone establish these ABI
semantics, TLS placement or guarded/low-VA mappings. This probe has no LibGC;
the parent's low-VA requirement for subsequent JS/Web remains unvalidated.

Retain `aluminos_libc_tcb_layout_v1`, `aluminos_libc_construct_tcb_v1`,
`aluminos_libc_publish_initial_tls_v1` and `_ZN5mlibc9init_libcEv` alongside the
entry. Establish initial TCB, keys, DTV, TLS and secure nonzero canary before
protected C++ frames. The construction helper does not allocate or install FS;
the publication helper assumes the real FS/TCB is already installed. Absence of
`TcbSet` as an import does not remove the parent's architecture-level FS setup
and scheduling preservation obligation. Use the compiled layout descriptor,
real thread identity, and compare-and-block futex semantics without lost wakeups.
Provide real argv/environment storage through `Startup`.

The final map retains eight init pointers (64 bytes): libc startup priority 50,
stdio priority 51, then TextCodec Decoder, TextCodec Encoder, AK Format, libc
global config, locale and time. Preinit is empty; one fini pointer (8 bytes)
resolves to `__mlibc_do_destructors`. Preserve priority ordering and once-only
initialization/shutdown while allocator and services remain live.
See [lifecycle relocations](evidence/sections-x86_64/04/lifecycle-relocations.json).

There is no `.tdata`; `.tbss` is **0x23c (572) bytes, alignment 8**: allocator
0x230, locale 8, errno 4. See [lifecycle sections](evidence/sections-x86_64/04/lifecycle-sections.txt).
These are diagnostic subset measurements, not final ELF `PT_TLS` values or a
TCB offset. Compute final variant-II TLS size/alignment/offset from the parent's
actual linked image; do not hard-code 572 (nor the earlier 960) in the scheduler.

## Artifacts and reproduction

All remote paths below are on `spark-2`, under
`/home/crab/Projects/AluminOS-cxx-entry/`.

Use the **original** `build/x86_64-native-entry/libaluminos-native-entry.a` and
original library list, replacing exactly these three archives with files in
`build/x86_64-native-entry-sections-04/`:

```text
libc.a        50ed7a27755b12dcfe260539a446aa77bb8ea4d194006cb401ef6f925af15b93
liblagom-ak.a e11dde3b6a0903467eb1883930aeb527ab3a4c9818676fcbc72386947283826e
libicuuc.a    cf3d3d541ba7d2522a0efe6a92e4fe8b2ac0ac2fc53004ba89fa73be81b73672
```

Do not link the earlier coarse `entry-closure.o` instead: its merged sections
would lose this GC improvement. Do not install these archives over the sysroot.
The original strict command and baseline hash manifest are preserved with the
new evidence; [artifacts.sha256](evidence/sections-x86_64/04/artifacts.sha256)
records the final archive and recipe hashes. Large archives stay on Spark2.

Upload `rebuild-sections.py`, `audit-sections.py` and `reproduce-sections.sh`
to `recipe/personality/libc/native-entry/`, then choose a **fresh** output path:

```sh
ssh spark-2 'sh ~/Projects/AluminOS-cxx-entry/recipe/personality/libc/native-entry/reproduce-sections.sh ~/Projects/AluminOS-cxx-entry/build/x86_64-native-entry-sections-reproduce'
```

The wrapper specifies the exact 18 translation units used in run 04. Each
compiler's original working directory and command plus original/rebuilt source
and object hashes are in [rebuilds.json](evidence/sections-x86_64/04/rebuilds.json).
All executed compile/link commands and statuses are adjacent. ICU's command is
expanded from the existing Makefile with a dry run and `-o putil.d` to prevent
remaking included dependency files. An earlier exploratory dry run omitted that
protection: dependency generation attempted to start clang but failed to load
libLLVM before compilation; it did not rebuild an archive. The final recipe
uses the protected command and isolated output.

[verification.json](evidence/sections-x86_64/04/verification.json) records passed
checks: every original input hash matches, archive member lists/order are
identical, every non-rebuilt member is byte-identical, and every rebuilt member
has the exact same exported definitions. Detailed per-member checks are in
`archive-preservation.json` and `export-preservation.json`. No target code ran.

## Measured progression and blocker evidence

Evidence directories preserve each strict failure, exact commands and hashes:

- **01: 108 → 76**, only personality sysdeps/glue split. Their coarse `.text`
  was the original demonstrated blocker.
- **02: 108 → 26**, plus 11 libc TUs. The preceding live map and their undefined
  `SysdepImpl` references exposed unistd/stat/pthread/threads/fcntl/stdio/time/
  POSIX stdio/file-I/O/stdlib/termios operations in coarse `.text`.
- **03: 108 → 26**, additionally AK Format/Time/Random. These contained live
  diagnostic/time/entropy references; sectioning did not eliminate imports.
- **04: 108 → 24**, additionally libc POSIX file-I/O and ICU `putil`. Run 03's
  relocation audit exposed coarse POSIX file-I/O pulling `fcntl`, and `putil`
  (45 functions in `.text`) pulling `localtime` → timezone setup → `sysconf`.
  Splitting these removed exactly `Fcntl` and `Sysconf` and the time TLS buffers.

Each run starts from original archives, uses one job, and writes a separate
output; the counts are strict link measurements, not symbol-list pruning.
