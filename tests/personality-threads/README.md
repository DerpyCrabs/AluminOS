# Native thread construction checks

Run only on Spark2/3, never locally. Isolated source path:
`/home/crab/Projects/AluminOS-runs/personality-threads-0073/source`.

```
python3 tests/personality-threads/verify-spark.py
```

The initial missing dependency/API failure is retained. A deliberate raw-stack
acceptance regression fails an assertion, then the four production-policy tests
pass. `--x86-only` resumes compilation without repeating passing tests.

The fixture temporarily adds the adapter module/dependency/export instantiation
and workspace exclusion in the isolated copy. It bypasses only C++ archive
input discovery in build.rs: actual Rust test-cxx paths compile, including real
Host, Frames, guarded mappings, TLS Owner and scheduler. No fake native backend,
Linux threading, final C++ link, VM, ARM or local build is used. Evidence hashes
identify the copied concurrent backend revision precisely. Parent owns module,
linker/helper, component termination and guest wiring; see ADR0073.

Object emission uses nightly `-Zno-link` and confirms all six C symbols plus the
unresolved genuine helper dependency. `--object-only` resumes code generation;
`--symbols-only` inspects existing combined objects. The first object attempt
inadvertently requested Cargo's default link too; its missing-C++-symbol failure
is retained as `x86-unintended-link.log`, followed by the successful no-link
compile. `x86-concurrent-vm-import-failure.log` records an older copied VM backend
missing its arch import; the owner's subsequent source was resynced unchanged.
`x86-symbols.log` retains libc and thread-adapter symbols from combined objects.

## P1 audit correction

Current focused gate: `python3 tests/personality-threads/verify-p1.py` on the
same Spark-only snapshot, followed by `verify-spark.py --x86-only`. Evidence is
separate in `evidence/p1-fix/`: old small-stack policy RED, three mutation REDs,
seven green host tests and current real x86 compilation/object exports.

The required parent hook is now `Hooks.mapping_stack: fn() -> Option<StackInfo>`.
It authenticates executing task/FS/owner or the genuine retained dispatcher
stack; absent evidence returns None. Admission checks actual RSP, >=1 MiB usable
size, and >=768 KiB remaining. Requested child stacks below 1 MiB are rejected.
Every owned map/unmap, rollback and reap is covered with no records borrow
across the callback. Host failures reach a nonreturning Host-free fatal before
outer-mask cleanup. Terminal-result tests use an exit-only subprocess and an
outer Drop marker; they are not hardware poisoning or guest execution tests.
`p1-fix/x86-tested.sha256` binds the current compiled source and final VM backend.

## R2 capacity-failure cleanup

`verify-r2.py` reproduces the old scheduler rejection-owner capture and requires
its `scheduler reentry` failure, then runs all ten existing/focused scheduler
model tests and the actual x86 adapter compile/object gate. Spark only, eight
jobs. Evidence is `evidence/r2-capacity/`; exact masked unsafe ceilings are in
`unsafe-counts.txt`. The new regression's rejected stack Drop calls the actual
scheduler `current_id()` with the caller allocation mask held. It checks honest
Capacity, one cleanup, unchanged occupied slot and restored mask nesting. The
hosted context backend cannot dispatch; this is real scheduler ownership and
lock-order testing, not hardware switching or browser execution.
