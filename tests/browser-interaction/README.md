# Focused Interaction bridge verification

Executed only on Spark3 (`spark-acb5`), fresh isolated source directory
`/home/crab/AluminOS-runs/browser-interaction-VqpGDbr8`, nightly-2026-10-26,
at most eight jobs. No local tests/builds, ARM target, QEMU, commits, kernel,
existing manifests, C++ or frozen image inputs were changed by this work.

Run in a fresh Spark2/3 copy containing this crate, the bridge, actual
services/interaction and the frozen interaction-v1.h:

```sh
python3 tests/browser-interaction/verify-spark.py
```

`red.log` records an intentional service-validity mutation: return true instead
of consulting Interaction::is_current. The actual export test fails after an
external system focus change. `green.log` records the restored implementation:
three passing focused tests, including 13 terminal-contract subprocess cases.
No unrelated suites run.

The host backend retains an actual Interaction and validates the actual test
thread ID. A tagging global allocator records allocations made under the native
RAII mask and aborts if they are freed outside it. Owned edit batches are inspected
and released through their actual exported callbacks; foreign selection callbacks
assert the mask is absent and service mutex is available. Tests cover US shift/
caps, invalid US keys, releases, dead acute, literal commit/cancel, clipboard
unset/empty/UTF-8, copy preserving composition, cut/paste action order, clipboard
shortcut requests, refocus generations, old-session Cancel, stale selection
release and external system invalidation. Terminal subprocesses cover inactive/
duplicate activation, wrong owner, flags/key/scalar/pressed/focus validation,
reentry, invalid UTF-8, oversized selection, unknown command and owned Paste.
Malformed-selection cases verify exactly one release before terminal failure.

`x86.log` compiles the bridge and instantiates the real six export wrappers for
x86_64-unknown-none. The compile-only backend calls unresolved root hooks; it
never fabricates a successful context or Interaction. `symbols.log` contains all
six global symbols. This is not actual kernel integration or guest input evidence.

`abi.c` checks every C descriptor field offset, size, alignment and all six
function types against the current header. Identical Rust layout assertions run
on the native host and compile on the x86 target. `c-layout.log` records the
freestanding clang pass. `source.sha256` pins tested sources/dependencies/header/
recipe/lock; `objects.sha256` pins remote x86 objects; `provenance.txt` records the
runner, isolated path and compiler. Documentation added after verification does
not alter tested code. No successful test was repeated without source changes.
