# ARM static startup verification

Spark3, max eight jobs, nightly-2026-10-26. No local builds/tests.

The real ARM linker script links `fixture.S` with a 64-byte-aligned initialized
TLS template, zero-fill TLS and all three lifecycle arrays:

```
clang --target=aarch64-none-elf -c tests/arm-cxx-image/fixture.S -o evidence/fixture.o
ld.lld -z max-page-size=4096 -T arch/aarch64/linker.ld evidence/fixture.o -o evidence/fixture.elf
llvm-nm evidence/fixture.elf > evidence/symbols.txt
ARM_CXX_ELF=<absolute fixture.elf> ARM_CXX_SYMBOLS=<absolute symbols.txt> \
  cargo +nightly-2026-10-26 test --manifest-path tests/arm-cxx-image/Cargo.toml
```

Two tests pass: actual linked template/headers/callback bounds and invalid
architecture/TLS/callback/relocation input. The initial test-package compile
included a production-only Frames import in its non-test build; cfg(test) on
fixture modules fixed that harness error. No fake Frames or runtime helper.
The fixture ELF is numeric parser evidence, never executed or treated as owned
kernel memory.

The actual current ARM kernel then passed:

```
scripts/remote.sh run --target aarch64 --case pass
```

Wrapper exit 0, Spark3 checkout `run.MbKuxuJV`, invocation
`run-1793081512401984236-980686`, guest
`aarch64-pass-1793081525209025904-980686`. Kernel layout validator, real KVM boot,
owned-view smoke, timer, ACPI/PCI and guest-shutdown checks all pass.
QMP RESUME→SHUTDOWN: **6.235571 seconds**. The normal image does not execute C++
constructors or allocate personality TLS. No such success is inferred.

The subsequent ARM scheduler library build passes with the new hardware-context
helpers. These helpers are not called by the preceding foundation guest; no
repeat boot was run for unused scheduler code. The context build, guest log,
fixture, symbols and exact source hashes are in `evidence/`.

`libc-relocations.json` records a fresh successful `llvm-nm` inventory of the
retained ARM libc archive on Spark2 and its SHA256: no IFUNC definitions. This is
not an inventory of a newly linked full ARM Ladybird image. Any future genuine
runtime relocation remains an explicit startup gate.

Proposed unsafe counts: cxx_image 11, context 11. Source review and policy
registration remain pending. Full ARM browser archives, authentic entropy/time,
foreground/display hooks and firmware device handoff remain integration work.
