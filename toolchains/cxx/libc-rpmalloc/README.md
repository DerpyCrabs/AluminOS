# Opt-in rpmalloc native port

Pinned rpmalloc2.0.1 commitbeef233c176b235587c0145f765e4316e5ca60d1,
archiveSHA256085182699f556b8aa303bd99592e21a04e4348b36ff30045bb694cc7ff151410.
Select upstream MIT license, retained in the archive. prepare.py verifies the pin
and transforms only a new source copy with exact single-occurrence replacements.

The default accepted allocator is unchanged. Private probes retain eager aligned
mapping. The public replacement reserves span VA and commits pages through the
existing typed callbacks; it refuses decommit and releases only exact extents.
Its rpmalloc/native objects include the current project runtime header before
inherited SDK headers. Other object commands and historical recipes are unchanged.

Foreground initialization uses the accepted sole-initial-owner contract and
preserves errno. Internal mlibc TLS-key wrappers avoid early GlobalConfig tracing.
Native thread identity is the stable compiler TLS address, not a Linux register
assumption. Key-operation failures terminate instead of being ignored. Ordinary
thread destructors release heaps; diagnostic counters observe actual cleanup.
Clock/sysconf/yield go directly through the existing personality interface.
No new authority or unsafe Rust boundary is introduced.

compile-probe.py compiles only private objects on Spark2 with pinned accepted
ABI flags. build-trial.py --rpmalloc-smoke links a private diagnostic alongside
the existing public allocator, modifies only the OS entry adapter, and verifies
all74 Ladybird/dependency archives unchanged. The guest probe exercises valid
allocation sizes, usable size, alignment, realloc contents, dirty reuse/calloc,
unique live allocations, foreign frees, creator exit/late free/reuse and actual
large owned unmapping. It is not a complete public allocator ABI acceptance.

Evidence: tests/runtime-performance/allocator/{alternatives02,rpmalloc}/.
The public replacement is in ../libc-rpmalloc-replacement and selected only with
build-trial.py --rpmalloc-replacement. It rebuilds every allocator-header consumer
and the bridge together. The companion --rpmalloc-api-smoke verifies native
startup, failure preservation, errno, alignment and thread lifecycle; it is omitted
from benchmark candidates. Corrected public-native03 additionally verifies real
Google search and scrolling. No browser performance acceptance is implied.

The public interface permits alignment beyond upstream's 256 KiB limit. Direct
aligned results remain strictly within the first 256 MiB span; the huge-allocation
metadata mask must therefore be SPAN_MASK, not the upstream 16 MiB page mask.
Larger alignments use a prefix within a same-family allocation. The focused old
failure and corrected test are retained in rpmalloc/alignment-correction.

Downloaded upstream archives are ignored build inputs, retained locally rather
than committed. `prepare.py` enforces the exact archive SHA256 and source root;
provide that pinned input beside `compile-probe.py` before building on Spark2.
Existing remote artifacts remain under `/home/crab/Projects/AluminOS-rpmalloc-runtime01`.

`isolated-reserve-commit.py PARENT SDK UPSTREAM_TAR FRESH_OUTPUT` is a separate
Spark1-only diagnostic recipe. It authenticates parent descriptor `d9314e4d`,
compiler `4060e277` and upstream archive `08518269` (full pins in the recipe),
replays recorded compiler flags and hashes actual compiler dependencies. Only
`rpmalloc-rpmalloc.o` and `rpmalloc-native.o` may change; every other libc member,
Ladybird/dependency archive, bridge and resource remains identical. Existing
reservation/commit/release ABI imports replace eager aligned backing; no GC or
IRQ code changes. Historical recipes are preserved.

The executed derivative is
`osreservecommit-perf01@a809f323dfa9ec3a79dd6a3ef5804e287674cc5a90fc76a118e6bb4762addc42`.
Its descriptor explicitly remains unaccepted. Desktop-media and ARM UX admission
allow only this exact explicit candidate or the unchanged default `d9314e4d`;
the combined presentation candidate is separate. ARM UX requires an explicit
absolute trial store for the derivative, uses identical 8GiB/legacy-idle settings,
and authenticates inputs before building. No increased-RAM fix or workload
qualification follows from this admission.

Spark1 source/output root is
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/`.
Raw receipts are `target/reserve-candidate01/` (frozen parent, commands,
dependencies, old/new member hashes, `reserve-commit-proof.json`),
`target/reserve-freeze01/`, and `target/reserve-inputs01/`. The parent bundle is
`/home/crab/Projects/AluminOS-platform-d72254c1/target/cxx-trials/osrasterinterface01`;
SDK is `/home/crab/Projects/AluminOS-cxx-arm/browser-base`.
Four recipe controls, six ARM admission/build-plan controls and seven xtask
controls (one existing ignored) pass remotely. Logs are respectively
`target/reserve-recipe-controls01.log`, `target/reserve-admission-arm01.log`,
`target/reserve-admission-xtask01.log`. Reproduce with
`python3 -B toolchains/cxx/libc-rpmalloc/test_isolated_reserve_commit.py`,
`python3 -B tests/desktop-ux/test_arm.py` and
`cargo +nightly-2026-10-26 test -p xtask --test desktop_media`, two build jobs.
Matched workload images are retained in `target/memory01/build-{eager,reserve}/`;
both initial display-preflight failures remain there without workload claims.

`compose-runtime-reserve.py RUNTIME DONOR BASELINE SDK NEW_OUTPUT ID` stages a
distinct Memory05 derivative on the assigned Spark1 checkout. It pins cb26,
a809 and d931, requires cb26's entire libc to equal d931, then copies only the
two authenticated allocator occurrences using the reviewed occurrence-preserving
archive helper. Every other runtime leaf stays byte-identical; descriptors and
defaults remain unaccepted/unchanged. Run the five pure guards with
`python3 -B toolchains/cxx/libc-rpmalloc/test_runtime_reserve.py`.
The exact derivative, freezer receipts and prospective full-workflow gates are
recorded in [Memory05](../../../tests/desktop-ux/MEMORY05.md). Composition does
not authorize a guest before parent source/candidate/plan review and runtime20
release.

Public replacement command and callback regressions are in
`test_public_reserve_commit.py`. Its five command controls need Python;
callback execution requires the explicit pinned ARM compiler/header/output
variables described in the test. Keep build receipts and measurements ignored;
callback mocks alone do not establish guest physical-memory savings.
