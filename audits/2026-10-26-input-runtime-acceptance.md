# Independent finite x86 input runtime acceptance — 2026-10-26

Disposition: **PASS for the retained x86 native polling input fixture; no blocking finding in this acceptance scope. This is not whole-goal acceptance.** The actual guest closes the runtime gate left by `2026-10-26-idle-input-handoff-source.md`. The original aggregate invocation failed; its guest subcase passed. Those outcomes must remain separate.

Only this audit was written. No builds, tests, VMs, agents or implementation changes were performed. Work consisted of source/log reading, read-only local and Spark2 artifact/hash inspection, and viewing existing PNG conversions after comparing their decoded pixels to the actual PPMs. Saved passing checks were not rerun.

## Evidence and identity

Local evidence root: `target/remote-evidence/spark-2/input-wiring.Mbyem7M2/`. Invocation: `logs/run-1793040334262310746-1688411/`. Guest: `x86_64-input-1793040347048988537-1688411/`. Remote retained root: `spark-2:/home/crab/Projects/AluminOS-runs/input-wiring.Mbyem7M2/target/xtask/logs/run-1793040334262310746-1688411/`.

The invocation-level source manifest SHA256 is `d67585c3484f7fd639e7ba1ce54bac342d03bf5d396192535b34626a7f3a787a`; guest and invocation manifest bytes are identical. Independently hashed all **575 retained remote source files: zero mismatches**. Comparing manifest entries with current local files gives 569 matches, two differences (`adr/0037-firmware-virtio-input-handoff.md` and the host-only assertion in `xtask/src/memory_probe.rs`), and four root run logs absent at the local repository root. The latter are `input-build.log`, `input-config.log`, `input-guest.log`, `input-policy.log`; all four are present and matching inside the retained remote source snapshot. Runtime implementation and oracle sources match the manifest. This is byte provenance for the recorded run, not a reproducible-build or cryptographic attestation claim.

Independently checked all four `image.sha256` records against remote retained FAT files, the QEMU executable record, both firmware records and the single `qemu-roms.sha256` record: zero mismatches. Principal identities:

- Kernel: `3e53a6607f2b0739ed006f4f762b126809e088b2047d5fafada80d42e9d0c4ae`.
- Launch contract: `290c29390d4c5081b780095aceaf54eb33575d2bbf0ce045de1940cc6d8f1ee1`.
- QEMU: `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`, version 8.2.2.
- OVMF CODE: `ad23261d43116abc3747d59a7837fbf578c9586a8993f4eeba064cd07eccb083`; pristine VARS: `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e`, matching the previously reviewed idle-input firmware premise.

`build-command.txt` targets `x86_64-unknown-none`, release, `test-input`, using the invocation's retained source. The original log records the actual guest release build finishing in 10.72 seconds. `command.txt` selects pc-q35-8.2, TCG, Nehalem-v1, one CPU, 512 MiB, modern virtio keyboard/tablet, retained boot files and explicit firmware. Spark2's aarch64 host toolchain does not constitute an ARM guest acceptance run.

## Actual guest, consumption and scanout

Read the complete serial transcript and QMP transcript. Serial records verified launch, two PCI input functions, `DEVICES claimed=2 queues=4 dma=active`, `INPUT ready keyboard=1 pointer=1`, `INPUT result keys=ab pointer=620,335 window=568,320`, display-ready 1024×768, and `TEST PASS`. These agree with the actual Driver/Domain/BME handoff and native polling path reviewed in the preceding source audit; they do not turn BME alone into proof of DMA safety. The runtime result is conditional on actual device batches, completed primary press/release and ordered `a down/up, b down/up`, focus and final geometry. Current matching source retains IRQ masks around both allocating render/present expressions. Prior redraw B1/B2 remain closed; Host36 accounting approval is inherited from the preceding source audit, not newly broadened here.

QMP contains baseline screendump/ACK, eight separate ordered input commands/ACKs (absolute position, primary down, drag position, primary up, a down/up, b down/up), final screendump/ACK and quit/ACK. Absolute coordinate payloads are 16015/10894 followed by 19859/14312. Exactly one SHUTDOWN event reports `guest=false`, `reason=host-qmp-quit`. `result.txt` records exit Some(0), timeout false, no rejected lifecycle event, both scanouts checked, eight commands acknowledged, quit requested/acknowledged and `Ok(Pass)`. QEMU stderr is empty. QMP ACKs are corroboration of host delivery; the reviewed guest predicate supplies native consumption evidence.

Both retained checker outputs say `native input scanout: entire RGB raster verified`. Read the matching whole-raster oracle source; no checker was rerun. Independently hashed actual PPMs against their recorded SHA256 files and decoded both PPM/PNG pairs: each is RGB 1024×768 with exactly equal pixels. Independently viewed those existing PNGs: baseline has the two overlapping windows; final moves the top window from (448,240) to (568,320), exposes the old area and shows the white cursor at (620,335). These are conversions of this actual guest's retained PPMs, not mock or replacement screenshots. Raw keys are established by serial plus source predicate, not by pixels.

Artifact SHA256 anchors:

- `input-baseline.ppm`: `ca1eba5d5bc04536797bc065476603022e3e4a6f26e43401d3e735996eedbcba`.
- `display.ppm`: `dfbe3db661a2797f7f8222fa19260255097481bfa0f2f7cf9976930cf281c06e`.
- `serial.log`: `526e5c5afd59043594d70bdb51a811df432bdd251eaba9ab755532740a2e1fe2`.
- `qmp.jsonl`: `9ecec506938d25f5c479c24eb09694ac0b9faeaeb30bd1dbb3ce64d14353ba3b`.
- `result.txt`: `a8463c89c07a0d47f1a09832e5b5c992938113d81da5e0fdc81f23f362f118e1`.

## Original aggregate failure and separate host correction

The original aggregate exit 1 is preserved, not relabeled as success. Invocation `host-result.txt` retains the Cargo exit-101 error. Read the original remote `input-guest.log`: the sole reported test failure is `memory_probe::tests::immutable_cases_and_expected_verdicts`, line 692, actual 11 versus expected 10; its unit result is 16 passed / 1 failed / 1 ignored. The log subsequently records successful guest verification and ends with the host-test error. Its SHA256 is `ec3ea69e37c075155fe5a5f77f2162bea73c3f5b58a68e7200383a21e407d53f`.

Compared the retained source with the corrected remote `xtask/src/memory_probe.rs`: exactly one line changes, `assert_eq!(cases.len(), 10)` to `assert_eq!(cases.len(), 11)`. This test-only correction does not change the guest image or invalidate its acceptance evidence.

The separate saved `input-host-correction.log` is now available locally and remotely with identical SHA256 `48e90bb0c893e04648b2c78922f192702f7048c197e798646d3dd10f5ae66e6c`. It records `xtask host-test --target x86_64`, the corrected xtask unit result **17 passed / 0 failed / 1 ignored**, the three desktop input tests passing, input harness tests **2 passed**, subsequent host suites and Python checks passing, and ends with `arch-check: bootstrap source policy passed (not a runtime architecture audit)`. The real-QEMU unit test remains explicitly ignored. Inspection found no separately saved process-exit record for this correction; the completed-success log sequence is independently observed, while explicit correction process exit status remains parent-owned reporting. This does not erase the original failure or claim that the original aggregate command passed.

## Exact acceptance boundary

Accepted: this retained x86 QEMU launch's authenticated idle keyboard/tablet handoff through actual native Driver/Domain/BME initialization, polling delivery, focus/title dragging, ordered raw a/b key transitions, baseline/final full scanout and checked host-quit lifecycle. No blocker remains for that finite fixture.

Excluded: IME, text composition, clipboard, Ladybird integration, general DMA or arbitrary firmware-active-device takeover, hardware validation, ARM guest acceptance, broad interactive desktop readiness and whole-goal completion. Further integration outcomes or explicit host-correction process status supplied by the parent must be reported as separate evidence, without rerunning this passing guest merely to obtain an all-green original aggregate history.
