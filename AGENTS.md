# Repository instructions

## Choose the verification target

- For a physical Intel display issue, use Mind with the Intel GPU. For a device
  probe use `scripts/remote.sh intel-gpu-check --machine mind`. To verify a
  visible application defect, also exercise the affected application and display
  path. The `intel-gpu-test` action runs software tests even on a Spark.
- For a change to a shared OS workflow, exercise that workflow on Mind (x86_64)
  and an available Spark (aarch64) from the same revision. Select the machine
  from the runner inventory and the application at runtime.
- When diagnosing a previous run, start with
  `target/remote-evidence/<runner>/latest.json`. Confirm the report belongs to
  the affected run and inspect its linked evidence before scheduling another boot.

## Tests and generated artifacts

- Run fast source checks, bare-metal crate compile checks, and focused host unit
  tests locally on the desktop with `scripts/local-check.sh` (or directly via
  `python3 -B scripts/arch-check.py` and `cargo +nightly-2026-10-26 test -p <crate>`).
  Use `scripts/remote.sh host-test --filter <pattern>` when cross-architecture
  (aarch64) or runner-cached suites (e.g. `aluminos-ext4`) are needed, and
  `scripts/remote.sh system-check --machine mind` for full system validation.
  The default unsafe budget for an unlisted Rust source file is zero. Only
  `.rs` files with a positive unsafe count need entries in `unsafe_budget.toml`.
- For DerpL modules, query stdlib/SDK signatures with `derp guide api <query>`
  and module/type metadata with `derp inspect` before guessing APIs.

- Implement regression tests for changed behavior and verify the requested
  outcome. Logs and screenshots are supporting artifacts, not substitutes for
  executable tests.
- Write generated run output under ignored `target/` or `artifacts/`, or to an
  external archive. This includes traces, screenshots, per-event measurements,
  offline replay output, source manifests and captured command transcripts.
  Do not create new source-tree evidence directories for generated output.
- Keep only concise result summaries, reproduction commands and artifact
  locations in reviewable documentation. Do not paste raw logs or repeated
  per-run JSON into documentation or the diff.
- Preserve raw data needed to reproduce a conclusion in an ignored or external
  archive. Do not delete failed runs or unfavorable results to improve a claim.
- Before handing work back, inspect both `git diff --stat` and
  `git ls-files --others --exclude-standard`. The diff stat omits untracked
  files: check their sizes and contents too. Move generated output out of the
  reviewable file set and verify the ignore rule before reporting completion.
- Do not force-add generated output. Small, deterministic test fixtures belong
  in an explicitly named fixtures directory and must be consumed by a test;
  a benchmark run dump is not a test fixture.

## Verification

- Verify behavior, not just compilation. For UI changes, exercise the affected
  interaction and inspect its rendered result.
- Repeat passing checks only after relevant changes or new evidence. Diagnose
  runs that substantially exceed their normal duration.

## Verification on available hardware

- Verify hardware-specific behavior on the connected device. Skip configurations
  whose hardware is absent and identify them as untested in the result. Their
  absence does not block completion or require reconnecting equipment.
- Exercise affected shared workflows on available x86_64 and aarch64 runners
  using the same changed source revision. Build and boot the system, verify the
  requested behavior end to end, complete host validation and shut down normally.
- Diagnose failures on present hardware. A failed build, driver probe or test
  on an attached device is a failure, not evidence that hardware is absent.

## Build and VM diagnostics

- Use the normal `scripts/remote.sh` process; it reuses runner build outputs.
- Before repeating a VM run for diagnosis, read
  `target/remote-evidence/<runner>/latest.json` and the linked `summary.md` or
  `summary.json`. Reports include final validation outcomes, timings, serial/QMP
  evidence, errors and retained remote build paths. Earlier reports remain in
  their invocation directories.
- `outcome.json` records completion of all host validators. `TEST PASS` and an
  intermediate `result.txt` alone are insufficient; expected negative tests can
  legitimately complete with a guest `TEST FAIL`. Diagnostic acceptance notes
  still apply even when harness execution succeeds.
- Use `serial-events.jsonl` for host-observed boot chronology and
  `failure-state.json` for timeout/QMP failures. Raw logs are authoritative;
  report excerpts can be truncated. Inspect retained images/logs or rerun a
  validator on saved evidence before booting again. Rebuild/retest when relevant
  inputs change; a previous successful report is not evidence for a new image.

## System builds and deployment

- Before running builds, tests, VMs, or other workloads on Spark nodes
  (`spark-1`, `spark-2`, `spark-3`), check `derp-llm-provider status` to see
  which nodes are `[idle]` vs `[busy]` hosting an LLM. `spark-3` is fine to use
  for AluminOS builds, tests, and VMs even when `[busy]`, because it hosts a
  lightweight model. For `spark-1` and `spark-2`, prefer `[idle]` nodes (check
  load/RAM on `spark-1` as it may also run personal services) and avoid
  overloading them while `[busy]` with a large LLM.
- For bare-metal Mind deployments use `scripts/remote.sh deploy-physical` and its installer
  `toolchains/boot/install_physical.py`. Never hand-copy EFI files alone. Sync ext4
  `/res/` and `/licenses/` from the same build and verify Linux stays first in BootOrder.
  See [physical boot](docs/physical-boot.md).

- The current DerpBird port replaces earlier browser ports. Do not maintain a legacy
  engine variant, restore old-engine builds, or add fallback to old archives.
  Retain previous run artifacts as evidence; migrate the production entry and
  remove obsolete build paths as part of the replacement.

- Desktop: edit, sync, Git, and fast local iteration (`scripts/local-check.sh`:
  `arch-check`, bare-metal crate `cargo check`, and focused Rust/Python host unit
  tests). Use the shared `scripts/remote.sh` runner for full OS image builds
  (requiring runner-cached SDK/browser/firmware inputs), `system-check`,
  cross-architecture verification, and VMs on Mind and spark-3.
- Mind tests x86_64 with the available GPU, including NVIDIA passthrough when connected; the Sparks test aarch64
  with a virtual GPU. These are hardware configurations of the same system,
  not separate products or application-specific build pipelines.
- Keep architecture, host selection and device configuration separate. Shared
  application/runtime capabilities must not be gated by a machine name or an
  unrelated CPU architecture. Hardware-specific drivers may require the actual
  device and its documented firmware/DMA/interrupt contract.
- Preserve incremental build caches and publish images on their execution runner.
  Application and diagnostic selection is a runtime operation.
- Preserve the A2000 VFIO/QEMU/ROM pins when exercising that physical device.
- The deployment owns one persistent root selected by `system-root.json`.
  Runs operate on transaction copies; only successful host validation publishes
  new state. Keep profiles, saves and installed assets across applications.
  Retained generations and failed candidates are evidence, not image variants.
- Check the engine revision in guest startup evidence, not the newest build
  directory. A component test, packaged archive or successful link does not
  establish that the displayed browser uses that engine.
- Fix recurring launch mistakes in the shared runner with regression coverage;
  do not accumulate handwritten alternative launch scripts. QEMU preflight
  must reject missing or mismatched inputs before rebuilding the browser.
- VFIO `--timeout` is a maximum per cycle (1..300 seconds), not a required
  observation delay. An explicit drag duration must be shorter. Choose the
  shortest bound suitable for the affected check; do not lengthen unrelated
  checks to match an observation session.

- One complete OS image per computer. Application or test selection must not
  change kernel composition or replace its runtime. Use ordinary runtime commands
  for diagnostics and shutdown; do not build self-stopping image variants.
- `ALUMINOS_EXT4_READ_DIAGNOSTIC=1` runs two shared-root clients on admitted
  SMP homes before the selected application, using the same machine image.
  The runner installs/removes its deterministic file only in the root transaction.
  Check both the client result and final root verification; lifecycle counters in
  `architecture-metrics.json` distinguish owner concurrency, cache assembly and
  emergency GPU/display watchdog wakes. Missing counters are not zero activity.
- GPU shutdown qualification uses the ordinary Ctrl+Alt+Delete system command
  and verifies joined producers, GPU retirement and clean filesystem shutdown.
