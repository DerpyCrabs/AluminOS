# First native C++ entry (x86-64)

The original 108-import result below is preserved as historical evidence.
The follow-up [targeted section rebuild](SECTIONS.md) measures **24 imports**,
with strict failure and unchanged original archives.

This directory provides a real, compiled Ladybird entry archive and a measured
static-link closure. It does **not** provide a booted runtime or a backend.
Only new files were added. The build ran serially on Spark2; no engine/sysroot
rebuild, local build/test, ARM target, VM, agent or commit was used.

`uint32_t aluminos_native_entry_v1(void)` in [entry.h](entry.h) constructs a
heap-backed `AK::String`, calls `URL::Parser::basic_parse`, checks the HTTPS
scheme, host, port, path count, query and fragment, then destroys its local
objects before returning. Return values are 0=checks passed, 1=String error,
2=parse failure, 3=field mismatch. Upstream fatal allocation/assertion paths
remain fatal; this is not an exception/recovery boundary. No C++ object escapes.
The URL does not initiate a network request.

The sources come from the existing Ladybird pin
`197c851802f23cf956800d8dfe5083e18a424490` and its existing native patches, as
recorded by [the browser handoff](../BROWSER-NATIVE.md). Source and archive
hashes for this build are in [hashes.json](evidence/x86_64/hashes.json).
`entry-disassembly.log` records actual String/parser relocations and destruction
paths to `free` and `did_destroy_fly_string_data`; this establishes compilation,
not successful execution.

## Reproduce on Spark2 only

Upload this directory to the matching recipe location without replacing sources
or sysroots, then run:

```sh
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/personality/libc/native-entry/build.py'
```

The recipe rejects other hosts. It uses one job, the existing LLVM 19 tools,
x86 sysroot and the closest working `AK/String.cpp` compile command. It adds
function/data sections only to the new entry; existing archives are untouched.
No download/configure/ninja/engine rebuild step exists in the recipe.

All following remote paths are absolute under
`/home/crab/Projects/AluminOS-cxx-entry/` on `spark-a862`:

- Source recipe: `recipe/personality/libc/native-entry/`.
- Inputs: `build/x86_64-browser/lib/liblagom-{url,textcodec,unicode,ak}.a`;
  `sysroots/x86_64/usr/lib/lib{icuuc,icudata,simdutf,c++,c++abi,c}.a`;
  `sysroots/x86_64/usr/lib/aluminos/libclang_rt.builtins-x86_64.a`.
- Outputs: `build/x86_64-native-entry/entry.o`,
  `build/x86_64-native-entry/libaluminos-native-entry.a`, and
  `build/x86_64-native-entry/entry-closure.o`.

The 7,232-byte entry archive is also included in
[evidence/x86_64](evidence/x86_64/libaluminos-native-entry.a), SHA256
`bf42b6cb23ceb626b846d52ce83fc32d29e1e1b51f28df8479941ec18d0ce946`.
The 50,452,368-byte relocatable closure remains on Spark2, SHA256
`f785e7fc7fbc89fd6645097459b1c99d93fb00f6c55edf317aa3283f9deb203a`.
It intentionally retains unresolved references. It is not an executable or a
replacement library. Prefer the small entry archive plus the original libraries
for parent integration: a partial link merges sections and limits later GC.

## Strict-link evidence and its limit

The final strict link consumes the **original archives directly**, with
`-static --no-undefined --gc-sections --error-limit=0`, an archive group and
explicit roots. It does not use whole-archive, unresolved-symbol suppression,
stubs or fake libraries. The separate `-r` link is only an inspectable intermediate.

[The command](evidence/x86_64/strict.command.json),
[map](evidence/x86_64/strict.map),
[extraction reasons](evidence/x86_64/strict-extract.tsv), and
[retained members/sections/hashes](evidence/x86_64/retained-objects.json) identify
the exact 164 retained archive members in 12 libraries, including the new
entry archive. ICU i18n was tried, found unretained, and removed from the final
library list. `libicudata.a` is real ICU data needed by the URL/IDNA closure.
LibCore, LibJS, LibWeb and LibWebView are not linked into this probe.

The strict link exits 1 with exactly **108 personality imports** and no other
undefined runtime symbols; [undefined.txt](evidence/x86_64/undefined.txt) is the
sorted deduplicated list, and `strict.log` preserves referring objects/functions.
This is the actual remaining set for these archives and roots, **not** a claim
that all 108 services execute when parsing the fixed URL. In particular,
`libc.a(sysdeps_aluminos_sysdeps.cpp.o)` places the sysdep wrappers together in
`.text`; `sysdeps_aluminos_glue.cpp.o` does the same for TCB/glue routines.
GC cannot remove individual functions in these live sections. Larger AK/ICU/libc
translation units likewise keep more than the source-level call graph needs.
No smaller service surface is asserted by deleting symbols or ignoring errors.
A future targeted function-section rebuild of coarse translation units may
reduce this set; this task has not rebuilt or rewritten those inputs.

## Parent retention and entry

Use the existing target C calling convention (x86-64 SysV, no red zone), matching
mlibc ABI 7 headers and the kernel code model. Call from Rust only after bootstrap:

```rust
unsafe extern "C" {
    fn aluminos_native_entry_v1() -> u32;
}
// In the parent's already initialized native-component execution path:
// let status = unsafe { aluminos_native_entry_v1() };
// Record/check status == 0 after the function returns and destroys its locals.
```

A live Rust call retains the entry. For an inventory link, use
`--undefined=aluminos_native_entry_v1`. Also retain the three public TCB layout,
construction and publication symbols recorded in `summary.json`, and explicitly
retain `_ZN5mlibc9init_libcEv` for this pin. Merely `KEEP`ing `.init_array` does
not extract otherwise unreferenced archive members: without that root libc
startup was absent and the misleading import count was 107.

[image.ld](image.ld) demonstrates constructor sorting, fini retention, TLS
sections and a linker-provided `__dso_handle`. Its `ENTRY` is an inventory root,
not an instruction to jump into this C++ function at reset. Merge lifecycle
rules into the real parent link script; do not use this diagnostic layout as a
boot loader. Bootstrap obligations and the LibJS continuation are detailed in
[ADR 0055](../../../adr/0055-native-cxx-entry.md).
