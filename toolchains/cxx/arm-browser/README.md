# Genuine ARM browser derivative (Spark1)

This is a compile/link input handoff, not ARM browser execution. No original
archive or upstream source was modified. All compilation ran serially on
Spark1 (`spark-13c3`), with LLVM 19.1.1 and original `aarch64-unknown-aluminos`
flags (`-mtp=el1`, local-exec TLS). No whole-upstream rebuild was performed.

## Integration

On Spark1, the authenticated frozen input set is:

```
/home/crab/Projects/AluminOS-cxx-arm/inputs-03
```

`inputs-manifest.json` has ordered archive records with basename, absolute
source, SHA256 and size. `link-inputs.txt` is the corresponding group order.
Use these with the ARM linker/startup contract, architecture native services,
and actual allocator bridge. No x86 allocator object is included. The genuine
libc native thread entry/TCB/startup helpers are in the refreshed `libc.a`.
The C ABI is the retained `entry.h`, `adapter/include/aluminos/browser-v1.h`
and `adapter/include/aluminos/interaction-v1.h`. Initialize native libc/TLS and
constructors before browser entry. All browser entry calls are owner-thread
operations. Refer to the existing BROWSER-NATIVE.md shutdown/service contract.

Architecture-independent resources are on Spark1 at
`/home/crab/Projects/AluminOS-cxx-arm/resources.tar`, SHA256
`113fa361647b353fddf55648e16510b2cadc6208c7e02634278efe2299edf7ed`.
These are the existing pinned x86 browser resources, not a replacement font set.
Mount their genuine `/res` contents through the native filesystem service.

## Derivation and verification

`base-archives.json` pins the original retained ARM dependencies copied from
Spark2's `~/Projects/AluminOS-cxx-entry`; no x86 archive is used. Refresh outputs
and all command/status/log evidence remain on Spark1 under
`~/Projects/AluminOS-cxx-arm/refresh-03`. Source overlays are retained there.
`recipe.lock.json` pins this exact recipe/source snapshot. `evidence/` retains
manifest, source/tool locks, member preservation and compile/link evidence.

The bounded refresh rebuilt these real objects:

* LibWebView: CoreLoop/EventLoop quit contract and current NativeView/Engine,
  including interaction, navigation, visibility and paint refresh behavior.
* LibWeb: Document/FormAssociatedElement focus/edit notifications and the real
  maxlength replacement-range correction, using the accepted existing patch.
* LibCore: owned AnonymousBuffer implementation, using the accepted patch.
* Entry: current navigation/input/interaction/layout consumer.
* libc: genuine current native sysdeps/glue, including thread entry, TCB
  construction and startup; unchanged upstream libc members remain original.

Every rebuilt browser object was checked as AArch64. Archive member order is
unchanged; only explicitly listed members differ. Original input SHA256 values
were rechecked. A rooted `ld.lld -r --gc-sections --start-group` closure succeeds.
Its undefined inventory contains parent `aluminos_*` services, C++ override/linker
boundaries and weak handlers, with no unexplained upstream helper. This is not
a successful final executable link or proof of runtime behavior.

Earlier attempts are preserved remotely as refresh-01/02. Attempt 01 exposed a
long-name archive-parser defect, fixed in this recipe. Attempt 02 used whole
archives for the entire dependency set and exposed genuine duplicate skcms and
C++ ABI definitions; the final rooted group extraction follows the working x86
consumer pattern and does not suppress duplicate-symbol errors.

Reproduce only into a fresh output on Spark1:

```
python3 ~/Projects/AluminOS-cxx-arm/recipe/build.py ~/Projects/AluminOS-cxx-arm/refresh-NEW
python3 ~/Projects/AluminOS-cxx-arm/recipe/freeze.py ~/Projects/AluminOS-cxx-arm/inputs-NEW --manifest ~/Projects/AluminOS-cxx-arm/refresh-NEW/inputs-manifest.json
```

The copied base workspace must remain intact. No bootstrap, package install,
firmware build, target execution or libc success stub was used. ARM final ELF
layout/startup, allocator backing, TLS ownership, native scheduler, entropy,
clock, firmware-authenticated input/network and browser acceptance remain parent
integration work. Section granularity of untouched ARM libc/ICU/AK can also
increase retained image size compared with the x86 fine-section derivatives.

## Fine-section continuation (refresh-04)

The first parent ARM browser link demonstrated unused imports retained by coarse
upstream libc objects. Refresh-03 sysdeps/glue already had function/data sections;
their callers did not. `fine.py` reproduces the accepted x86 section model for
12 genuine upstream libc members only: unistd, sys-stat, pthread, threads, fcntl,
stdio, time, posix_stdio, file-io, stdlib, termios and posix-file-io. No source
algorithm or API changed. Member order and all other bytes remain preserved.
No AK/ICU rebuild was necessary after measuring the actual final link.

New libc SHA256:
`98d8983670e47bcf993dcb84831a16ce7053b063d2c7261406f4e961b77623c7`.
Spark1 replacement: `~/Projects/AluminOS-cxx-arm/refresh-04/libc.a`.
Spark1 frozen full set: `~/Projects/AluminOS-cxx-arm/inputs-04`.
Spark3 frozen full set: `~/Projects/AluminOS-cxx-arm-activation/inputs-04`.
Original refresh-03/inputs-03 and `evidence/inputs-manifest.json` are unchanged.
The derivative manifest is `evidence/fine/inputs-manifest.json`.

The exact failed parent kernel object, allocator bridge, ACPI/compiler-builtins
archives, linker script and ordered browser inputs were copied without mutation
to Spark1. Replaying with the pinned nightly's rust-lld and `--no-undefined`
passes (exit 0), final ELF SHA256
`a09735bf65a11b449a663d6ddb679a61a96be8243cc04ab8e9844ef0aa6d7846`.
`fine-evidence/replay-rust.command.json`, status/log, parent input hashes,
source pins and preservation evidence retain this actual final link.
Earlier replay diagnostics record transient missing Rust temporary-archive paths
and LLVM19's inability to read LLVM23 Rust bitcode; replay resolves the retained
ACPI output and uses the exact pinned Rust linker. No symbol was fabricated or
suppressed. This is successful final linking, not ARM browser execution.

## Temporary stack-check diagnostic (diagnostic-05)

`diagnostic.py` builds a new derivative from refresh-04, replacing only the
original genuine `options_internal_gcc_stack_protector.cpp.o`. It prepends an
allocation-free fixed-size hex message in `__stack_chk_fail`, using
`__builtin_return_address(0)` and the current global guard through the existing
LibcLog import. The original panic follows unchanged. No arbitrary stack scan,
canary modification, protector disabling on browser callers or fabricated
runtime symbol is introduced. The TU's original no-protector build flags are
preserved, as needed for the upstream guard implementation itself.

Both Spark1 and Spark3 retain `~/Projects/AluminOS-cxx-arm/diagnostic-05/libc.a`,
SHA256 `ad39148ba64beb3bf3eb7718849edae786bfaea8f6155971618da21f1bafc0e6`.
`evidence/diagnostic-05/` retains exact overlay, patch, source/archive pins,
compile/disassembly/member-preservation records and derivative manifest.
The actual parent final link replay with this archive passes exit 0 on Spark1.
This archive deliberately logs the current guard on failure and is temporary
diagnostic evidence, not the production handoff. Parent owns the diagnostic
freeze and real guest invocation; baseline04 remains intact.

## Coalesced Core event wake (refresh-06)

The real Google run exhausted the1024 owned-task bound because each Core event
posted its own native wake, while each wake/direct pump could drain an entire
upstream batch. `personality/libc/browser/CoreLoop.cpp` now shares one immortal
atomic pending gate between `wake()` and `did_post_event()`. Producers reserve
one wake and transfer its owned capture. The owner callback marks itself ran
and clears the gate BEFORE processing: callbacks can post a subsequent wake.
Destruction clears only an unrun capture; a completed old capture cannot erase
a newer wake. No mask, lock or mutable borrow spans event processing. Existing
semantic deferred functions, timers, quit and owner-only capture destruction
retain their contracts. No queue bound was increased.

`wake.py` reproduces the bounded Spark1 build from the exact retained
`CoreLoop-wake.cpp` snapshot. Only CoreLoop.cpp.o in genuine LibWebView changes;
all other members/order and originals are preserved. Source SHA256:
`686ac20f39666ab34b26200c174b80167c026c3a79f533bb05be8e7a6d92186b`.
Archive SHA256:
`a4fdc34ce71c1087747e271ca61a1549da21d8666340fe0f1cfd90d2c6fad1f6`.
Spark1 outputs: `~/Projects/AluminOS-cxx-arm/refresh-06` and `inputs-06`.
Spark3 frozen full set: `~/Projects/AluminOS-cxx-arm-activation/inputs-06`.
All76 frozen archive hashes were verified after copying. Inputs04 remain intact;
no activation freezer or default lock was changed by this build.

`evidence/wake-06/` retains compiler commands, target disassembly, source/tool
pins, exact patch/overlay, archive member preservation and derivative manifest.
The genuine retained parent final link replay passes. The standalone host queue
model compiles the exact production helper extracted verbatim:80000 notifications
across8 producers consume one native slot; direct-pump drain, repost before old
capture destruction and unrun owner retirement checks pass. This model supplies
an explicitly test-only native queue and makes no guest/runtime acceptance claim.
Parent owns adoption and the real Google retry. Build/test stages were remote
Spark1, serial compiler/link invocations; test has8 producer threads.
