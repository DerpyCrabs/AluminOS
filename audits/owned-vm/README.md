# Owned virtual mapping evidence

Runner: Spark3, isolated `/tmp/aluminos-owned-vm.TRhbexi3`. Eight build jobs maximum.
No local test/build, no VM, no ARM target build. Source-only policy snapshot:
`/tmp/aluminos-owned-vm-audit.TRhbexi3`.

- `evidence/red.log`: new focused test before implementation, compiler rejects
  missing change planner and replacement publisher. This is a compile RED,
  not a guest permission-fault result.
- `evidence/focused-green.log`: 23 passing tests: removal (2), tables (15),
  manifest (6). Real x86 encoder and actual private permanent Store cover exact
  removal, RO protection, A/D updates, write capacity, retained table reuse,
  rejection of a callback that does no writes, and strict-vs-owned W^X policy.
- `evidence/removal-final.log`: final focused test also keeps an actual RW/NX
  high-half alias across RO/NX view protection and removal. It verifies that the
  retained alias is unchanged, remains present, and view removal makes its VA
  vacant. Same two tests pass.
- `evidence/x86-build.log`: normal production x86 freestanding compile/link.
- `evidence/x86-probe-build.log`: final production sources plus compile-only
  `compile-probe.rs.txt`, appended to the owned module in the isolated snapshot.
  Linker `--undefined=owned_vm_compile_probe` keeps genuine native map/protect/
  unmap implementations reachable. It creates no fake owner and is never run.
  Kernel main and Host are not changed for this fixture.
- `evidence/x86-excerpt.txt`: linked disassembly showing aligned leaf stores,
  actual CR3 reload on the publication result path, and the `0x30378` change
  stack frame. Complete disassembly remains on Spark3 as `x86-probe.disassembly`;
  `evidence/x86.sha256` identifies that file and the linked ELF.
- `evidence/architecture-source.log`: initial source-only policy output, before
  parent budget registration. Final source snapshot output is recorded separately.
- `host-hooks.patch`: exact suggested parent-only Host hooks, updated to the
  established `test-cxx` feature gate. Parent applied the hooks; this sub-agent
  did not edit Host or personality backend.

Commands on Spark3 (with `PATH=$HOME/.cargo/bin:$PATH`, `CARGO_BUILD_JOBS=8`):

```sh
cargo test -p aluminos-memory --test removal --test tables --test manifest
cargo rustc -Zbuild-std=core,alloc -Zbuild-std-features= --locked \
  -p aluminos-kernel --bin aluminos-kernel --release \
  --target x86_64-unknown-none --target-dir target-owned-x86 \
  -- -C link-arg=--undefined=owned_vm_compile_probe --emit=asm,link
llvm-objdump -d --demangle \
  target-owned-x86/x86_64-unknown-none/release/aluminos-kernel
python3 scripts/arch-check.py
```

The source policy scan uses a separate source-only snapshot because its scanner
excludes `target` but not custom `target-*` directories. The initial scan that
included build products was stopped; no result is claimed from it.

Guest acceptance remains parent-owned: map/read/write payload, RO→RW changes,
original Pages returned after unmap, released physical frames reusable, absent
lower/upper guards and post-release VA faults, NX and RO faults, and failure
quarantine. This evidence does not establish those guest outcomes or LibWeb
completion. See ADR0067 for bounds, HHDM alias semantics, and remaining limits.
