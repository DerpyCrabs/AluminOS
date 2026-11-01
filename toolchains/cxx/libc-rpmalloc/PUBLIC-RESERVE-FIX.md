# Public allocator span commitment fix

The public replacement recipe now compiles only `rpmalloc-rpmalloc.o` and
`rpmalloc-native.o` with commitment callbacks and the existing typed
reserve/commit interface. Previously its eager aligned callback requested the
entire 256 MiB span as physical backing, matching the retained ARM OOM trace in
`target/memory06-corrected03/eager/vm/serial.log`. That trace does not establish
a 256 MiB application string.

The native implementation, other object flags, private eager probe recipes and
existing candidate descriptors are unchanged. No candidate/default publication
or guest acceptance follows from this source fix.

Actual production include verification subsequently found that both the original
normal01 runtime header and the Spark1 SDK header lack Reserve/Commit/Release.
The public recipe now gives only the two core compilations the current project
runtime include **before** inherited SDK flags, and pins that resolved header
in those two provenance records. It does not modify the SDK or the other three
object commands.

The followup archive `target/public-reserve-build01/` retains the authenticated
original libc compile database (`ac2cb204...`), exact public-loop command
reproduction, old rejected precompile closure (`check02.log`, `admission.json`),
five passing command/include/provenance controls (`command-green02.log`, plus
the final include-assertion check), and `build-result.json`. Both full header
closures were authenticated before either actual freestanding ARM C object
compiled. `rpmalloc-rpmalloc.o` adds no undefined symbols; `rpmalloc-native.o`
adds exactly `AnonReserve`, `AnonCommit`, `AnonRelease`. Other public commands
are byte-identical. The first ignored harness run's setup failure is retained
as `check01.log`; it is not allocator evidence. No archive/kernel/image/guest
was built or published.

Focused Spark1 evidence is retained under
`~/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/public-reserve-fix01/`:
`red03.log` rejects the old builder on both core flag checks while preserving
the other-object check; `green04.log` passes all four tests, including both
actual `native.c` callback variants. Earlier harness-selection/missing-namespace
setup failures remain in `red01/02.log` and `green01/02.log`.

The callback test uses authenticated prepared headers and the pinned ARM host
compiler with mock typed services. It verifies eager whole-span requests versus
VA reservation followed by 64 KiB commitment, failed-commit accounting, errno,
explicit decommit refusal and exact release. These are executable source
contracts, not measurements of guest physical memory or workload closure.

Reproduce command checks with:

```sh
python3 -m unittest discover -s toolchains/cxx/libc-rpmalloc -p test_public_reserve_commit.py -k PublicCompileContract -v
```

For the additional callback test, set `ALUMINOS_TEST_CC` to the pinned ARM
`clang++`, `ALUMINOS_TEST_RPMALLOC_HEADER` to the authenticated prepared
`rpmalloc.h`, and `ALUMINOS_TEST_OUTPUT` to a fresh directory under that source
tree's ignored `target/`. Set the SDK host library search path as for the
existing pinned toolchain. Run the same command without `-k`. The test retains
compile commands, compiler output, callback output and source hashes.
