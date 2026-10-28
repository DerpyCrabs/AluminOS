# Alternative allocator screen

Spark1 /home/crab/Projects/AluminOS-allocator-alternatives02, CPU5, pinned
Clang19.1.1, -O2 -march=armv8-a -mno-outline-atomics, no LTO. All three use
private APIs behind identical noinline wrappers and volatile calls. Symbol
inspection confirms no public malloc/free/calloc/realloc overrides; harness
containers and thread support continue using host glibc.

Pinned sources:
- mimalloc2.5.2 commit2406cc5f3ab6d6e54fe560cdd66fa46eee775312 (existing accepted source).
- [snmalloc0.7.6](https://github.com/microsoft/snmalloc/tree/f126f1c94d624976d57568d2c6c8a80bc66549bc), archive66aaf04e41985e56c29c5919a4dcccde61eb7fd1495b08c1c0a6d2e1f9823094.
- [rpmalloc2.0.1](https://github.com/mjansson/rpmalloc/tree/beef233c176b235587c0145f765e4316e5ca60d1), archive085182699f556b8aa303bd99592e21a04e4348b36ff30045bb694cc7ff151410.
Archives retain upstream licenses. Native rpmalloc derivative selects MIT.

Same uncapped matrix as ../mimalloc-v3/:1/16/128/512MiB live payload,
random replacement/burst64, payload touch inside/outside timing, three samples
per cell. Allocator order rotates across cells.48 processes/144samples all pass
full content, unique-live-pointer and foreign-thread-free checks. No memory cap
was added. CSV backend name is private_allocator for every binary: the immediately
preceding JSON allocator header and commands.json identify the actual allocator.

First snmalloc compilation omitted CMake-provided configuration macros and failed;
failed-build01 retains that source/command/log. Corrected compilation supplies
upstream defaults SNMALLOC_USE_WAIT_ON_ADDRESS=1 and Linux futex/random header
availability. No upstream algorithm change. rpmalloc explicitly initializes and
finalizes the foreign-free thread and main thread; other allocators retain their
automatic cleanup. This is a host screen, not complete ABI/lifecycle acceptance.

rpmalloc improves allocator-only cells across these sizes/patterns; payload-touch
cells are mixed. snmalloc regresses here. These are single-process cell medians,
not independent process repeats or universal allocator rankings. They justify a
private native rpmalloc port, not replacing public allocation or claiming a browser
score. Native eager committed backing differs from Linux's lazy mapping behavior.
Raw samples, commands, source/binary hashes and medians.json retain all cells.

Post-run source-verification.json confirms every regular source file in all three
extracted trees matches its pinned upstream archive byte-for-byte. This check was
captured after the run and is not represented as a pre-build observation.
