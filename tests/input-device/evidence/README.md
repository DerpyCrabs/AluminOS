# Native input adapter evidence · 2026-10-26

Runner: `spark-3` / `spark-acb5`, isolated directory
`/tmp/aluminos-input-adapter-ZsP1FidZ`. Source was copied from the shared uncommitted
workspace without its `.git`, target or prior evidence. No shared runner checkout,
Spark1, local build/test, QEMU, subagent or commit was used. Every cargo command
used `CARGO_BUILD_JOBS=8`, `-j8`, `--offline`, nightly-2026-10-26.

## Results

- `red.log`: first new test target fails because input_device.rs does not exist.
- `green.log`: six actual adapter numeric helper tests pass: ordered LE halves,
  U16 single access, whole-scalar prevalidation, native failure propagation,
  malformed/cyclic capabilities and enabled/disabled MSI/MSI-X checks.
- `admission-green.log`: three tests of the proposed actual PCI Configuration
  transaction pass: verified BME/INTx-disable readback, ignored writes fail,
  inadmissible command/MSI/MSI-X fail before writes, cyclic capabilities fail.
- `halves-red.log` / `halves-green.log`: mutation changes the U32 high-half shift
  from 16 to 8, producing an assertion failure; restoring production code passes.
- `bus-master-red.log` / `bus-master-green.log`: mutation omits BME from the command,
  producing an assertion failure; restoring proposed native code passes.
- `core.log`: all sixteen existing actual virtio core tests pass (ten device models
  and six split-queue tests). These are host protocol models, not native DMA.
- `arm-link.log`, `x86-link.log`: first full real freestanding kernel ELF links.
- `aarch64-unknown-none-final-link.log`, `x86_64-unknown-none-final-link.log`: final
  links after formatting to associate the recorded source hashes with final ELFs.
- `*-symbols.txt`: actual NativeInput initialize/poll/set_led, Transport methods
  and instantiated actual virtio core appear in both final ELFs.
- `*-undefined.txt`: both empty; no unresolved link symbols.
- `*-elf.txt`, `compiler.txt`, `sha256.txt`: target, compiler and final artifact
  identity. Source includes fixture-only Host/Device changes; their hashes are
  intentionally not claims about the concurrently edited parent source.

The formatted source differs only in whitespace from the full host test pass.
Sensitivity restorations are byte-for-byte. Link warnings are recorded, not hidden;
no build failure is counted as a successful link.

## Isolated fixture and commands

`../admission-fixture.py` refuses execution outside an isolated Spark3 directory.
It writes the exact proposed Host/Device additions represented by
`admission-fixture.patch`, registers the two focused test targets in the fixture's
architecture-test manifest, and adds a module plus retained typed function
pointers in the fixture's kernel. These pointers force code generation for the
actual adapter without calling it or fabricating authority. Both full kernel
links use `-C link-dead-code`; this is a link proof, not parent boot wiring.
The script is deliberately one-shot. Parent owns merging the admission APIs and
actual main/workspace/policy edits.

The initial red run registered the input_adapter test before adding the adapter.
Subsequent commands, in the isolated remote root:

```sh
python3 tests/input-device/admission-fixture.py
CARGO_BUILD_JOBS=8 ~/.cargo/bin/cargo test --offline -j8 -p aluminos-platform-tests --test input_adapter
CARGO_BUILD_JOBS=8 ~/.cargo/bin/cargo test --offline -j8 -p aluminos-platform-tests --test input_admission
python3 tests/input-device/sensitivity.py
CARGO_BUILD_JOBS=8 ~/.cargo/bin/cargo test --offline -j8 -p aluminos-virtio
CARGO_BUILD_JOBS=8 ~/.cargo/bin/cargo rustc --offline -j8 -Zbuild-std=core,alloc -Zbuild-std-features= -p aluminos-kernel --bin aluminos-kernel --release --target aarch64-unknown-none -- -C link-dead-code
CARGO_BUILD_JOBS=8 ~/.cargo/bin/cargo rustc --offline -j8 -Zbuild-std=core,alloc -Zbuild-std-features= -p aluminos-kernel --bin aluminos-kernel --release --target x86_64-unknown-none -- -C link-dead-code
```

Host tests use numeric register models only; no fake Pages, Domain, Device or
Verified constructors were added. Native production types are compiled/linked
using the real kernel ownership APIs. No runtime PCI claim, hardware bus mastering,
DMA completion, interrupt or keyboard/pointer event delivery is claimed. Parent
owns guest execution and the first real claim diagnosis.

Unsafe counts: adapter **4** (2 impls + 2 scalar calls), new Domain API **0**
(dma.rs stays **7**), proposed Host/Device patch **0**, new Rust tests **0**.

## Parent integration

The reviewed admission patch is now merged into the actual Host/Device sources.
The adapter module and both test targets are registered, with exact unsafe
budgets. Spark3 snapshot `input-integration.z80duxf6` passes all nine tests in
`integration-tests.log` and the source policy in `integration-policy.log`.
The generated lockfile was copied back. No guest input success is implied.
Further target development and execution are x86-only per the user update.
