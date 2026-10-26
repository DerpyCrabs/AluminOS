# Independent final M0 bootstrap review — 2026-10-26

**Disposition: accept M0 only, with the documented bootstrap hacks. No remaining
blocking finding in the scoped fixes.** Acceptance was conditional on the parent's
final dual-target matrix; that condition is now satisfied by the saved evidence
inspected below and `audits/2026-10-26-bootstrap-matrix.md`. This is not acceptance
of the desktop/Ladybird goal or any later milestone. ADR-0006 is proposed future
memory-design preparation and is expressly excluded.

Read GOAL's current override, ARCHITECTURE, HACKS, ADR-0001–0005, the original
code and policy audits, bootstrap-responses, code-r2 and the parent matrix report.
Reviewed the R1–R3 harness changes and both P2 policy fixes independently. B1/B2
remain resolved by `audits/2026-10-26-bootstrap-code-r2.md`; their implementation
review was not repeated. No tests/builds/VMs were run, no extra agents were used,
and no implementation or vendor patch bytes were edited. Local work was source,
log and hash inspection; a read-only Spark2 source retrieval checked the final
formatting delta. There was no spark-1 access.

## R1 — resolved for bootstrap lifecycle certification

`xtask/src/lib.rs:43–75` rejects timeouts, missing/duplicate/conflicting exact
serial markers, signals and mismatched exit codes. ARM further requires exactly
one `guest-shutdown` reason and no reset/crash event. Reset under `-no-reboot`,
host QMP quit and host signals therefore cannot substitute for PSCI shutdown.
The x86 board continues to require its distinct 33/35 debug-exit codes.

`xtask/src/qmp.rs:115–119` starts QEMU paused; capability negotiation precedes
`cont` (`:40–51`). Structured JSON parsing records shutdown reasons and rejects
RESET/GUEST_PANICKED/GUEST_CRASHLOADED (`:21–35`). The socket is nonblocking,
read work per turn and message size are bounded (`:58–88`), and the same loop
owns process completion and deadline (`:123–168`). It pumps queued events after
exit, requires the start acknowledgement, kills/reaps its own child on timeout,
and cleans up on protocol errors (`:138–173`). Malformed/truncated JSON fails.
The parser relies on QEMU's reason enum rather than separately checking the
redundant `guest` boolean; both actual ARM records contain `guest: true`.

Negative coverage includes wrong shutdown reasons, absent/duplicate shutdowns,
reset/crash plus shutdown, contradictory serial/exit evidence and timeout
(`xtask/src/lib.rs:187–282`), and socket negotiation, fragmented/queued events,
malformed/truncated input, silent peer and unrelated-child survival
(`xtask/src/qmp.rs:206–256`, `xtask/qmp_fixture.py`). These are host fixtures,
not claims of executing every failure mode in a real guest. The final real
boots independently exercise the actual QMP handshake and ARM shutdown.

## R2 — resolved: the matrix includes the existing host regressions

`xtask/src/main.rs:356–378` runs locked xtask, ACPI and serial Rust suites, SPCR,
policy and snapshot Python tests, then architecture lint. `:423–427` requires
these before guest builds for `test`, and uses the same path for `host-test`.
`scripts/ci-matrix.sh:4` invokes both architectures through remote test;
`scripts/remote.sh:41–48` preserves a board failure while still trying the other.
The session logs below substantiate execution, rather than merely registration.
The explicitly ignored narrow real-QEMU host probe is not counted as a passing
unit test; the actual matrix supplies real QMP boot evidence.

## R3 — resolved for the current bootstrap inputs and concurrent invocations

`xtask/src/main.rs:429–450` exclusively creates an invocation directory, snapshots
source and builds from that snapshot. `xtask/snapshot.py:18–39` hashes the copied
bytes, preserves executable permission while removing write bits, refuses reuse,
and rejects links/special inputs. `:42–56` checks the complete file set and hashes
after compilation (`xtask/src/main.rs:122–129`). Cargo.lock, .cargo configuration,
build scripts, vendor files and dependency pins are included. Directory exclusions
are root-scoped in both copying and verification (`snapshot.py:23,47`), matching
upload exclusions (`scripts/remote.sh:25`); nested source named `target` survives.
The fixture verifies that case, independent copies, changed-source detection and
link rejection (`xtask/test_snapshot.py:11–48`). Reserved root caches and `.pyc`
are disclosed exclusions, not current native build inputs.

`xtask/src/main.rs:94–150` gives each architecture/variant separate Cargo and FAT
paths beneath its invocation, uses `--locked`, and makes the image files read-only.
The Limine cache is under the private snapshot root (`:55–91`); archive and EFI
pins are checked. Concurrent invocations therefore do not share mutable extracted
EFI, Cargo outputs or boot images. Firmware VARS is copied per boot (`:209–212`),
and QEMU reads the FAT image read-only (`xtask/src/lib.rs:155–169`). Shared installed
toolchains/registry caches are not asserted to be a hermetic build environment.

Each boot retains the source manifest, build command, toolchain/environment and
running-harness identity, kernel/EFI/config hashes, pinned firmware hashes, QEMU
version/command and raw serial/QMP/results (`xtask/src/main.rs:171–209,233–262,
278–345`). These resolve the original source/image identity gap; this is retained
provenance, not a reproducible-build or hostile-writer security guarantee. The
local retrieval intentionally omits source/build/VARS (`scripts/remote.sh:37`);
those remain remotely. I inspected the hash records, not a fresh remote rehash
of every retained image.

## Policy P2 findings — resolved without recurrence in snapshot/upload

`workspace = true` is rejected before alias/package/path allowlist processing
(`scripts/arch-check.py:161–172`). This includes allowed aliases and all recursively
visited normal/dev/build/target dependency tables (`:80–85`). Regression fixtures
cover renamed serialization and personality inheritance, plus an allowed local
path (`scripts/test-arch-check.py:96–118`). No workspace resolution is claimed.

The checker now excludes only the first relative path component
(`scripts/arch-check.py:120–121`), so nested output-like names no longer hide
ordinary source or whole crates. Fixtures check all four reserved names for
budgets, architecture, POSIX, unsafe growth, crate registration, valid nested
source and actual root-output exclusion (`scripts/test-arch-check.py:120–166`).
Snapshot and rsync use the same root-only directory rule, as noted above.
All 26 policy test methods passed on each final runner. The disclosed lexical,
macro/generated-source, vendor-identity and unresolved-Cargo-graph limits remain;
this approval does not turn the checker into semantic architecture proof.

The new JSON dependency belongs only to host xtask (`xtask/Cargo.toml:7–8`,
`arch/layers.toml:15–17`). QMP and JSON remain in host tooling; native dependency
allowlists and serialization rejection remain intact (`arch/layers.toml:7–14`,
`scripts/arch-check.py:165–172`). No native component transport, POSIX service API
or architecture dispatch was introduced by these fixes. ADR-0005:5–22 accurately
records this host instrumentation boundary, isolation tradeoff and limited claims;
accept its decision for M0.

## Final runtime evidence inspected

The following abbreviations denote original saved evidence files copied locally
from the retained runner directories (not newly generated reviewer results):

- **A**: `target/remote-evidence/spark-3/run.xp38qFGE/logs/run-1793007699946928474-261047/`
- **X**: `target/remote-evidence/spark-2/run.ZLco08nQ/logs/run-1793007719694745961-3829803/`

| Evidence subdirectory | Serial result | Exit / lifecycle |
| --- | --- | --- |
| A / `aarch64-Pass-1793007701773721765-261047` | PASS | 0; guest-shutdown |
| A / `aarch64-Fail-1793007707963380940-261047` | FAIL | 0; guest-shutdown |
| X / `x86_64-Pass-1793007721832631148-3829803` | PASS | 33 |
| X / `x86_64-Fail-1793007727455690433-3829803` | FAIL | 35 |

For every row, `result.txt:1–5` records the expected verdict, no timeout and the
matching classified result. ARM `serial.log:5–6` and x86 `serial.log:4–5` record
aligned ABI stacks and exactly the expected marker. Each ARM `qmp.jsonl:5` is a
single guest=true/guest-shutdown event, after handshake/start at lines 1–4;
no reset/crash event appears. Each `command.txt:1` selects the required board,
acceleration and one CPU; `build-command.txt:1` identifies the snapshot and
private build directory, with test-fail only for the failing variant.
Each `image.sha256:1–3` identifies kernel/config/EFI, with different PASS/FAIL
kernel hashes; `firmware.sha256:1–2` records the firmware inputs.

The enclosing `spark-3/run.xp38qFGE/session.log:32–83,106–122` and
`spark-2/run.ZLco08nQ/session.log:25–76,99–115` record successful ACPI, serial,
xtask/provenance, SPCR, 26 policy and two snapshot tests plus lint before boots.
The parent reports matrix exit 0; both complete session logs corroborate all four
successful expected-outcome checks.

Both invocation source manifests and all four per-image copies are identical:
SHA256 `efa4c1a978cf69768e59e917604db907ebaf7fc6871e1a93fb13e028e0fbe7e1`,
136 file records. This matches the manifest hash recorded in each provenance
file, alongside the actual dated Rust/C tools and harness executable hash.
My read-only comparison against the current checkout found exactly two changed
recorded files: `xtask/VERIFICATION.md` (handoff documentation) and
`xtask/src/main.rs` (formatting in record_provenance). Retrieval of the tested
main.rs from Spark2 confirmed only line wrapping/layout and an optional trailing
comma, with no behavioral change. **The matrix does not have an exact hash match
to current main.rs.** Acceptance relies on the inspected nonsemantic delta;
no untested semantic implementation change is included. The new matrix/final
reports are subsequent audit artifacts.

## Acceptance boundary

The prior independent B1/B2 resolution, scoped fixes above and final matrix
satisfy the M0 bootstrap criterion: both targets correctly distinguish passing
and deliberately failing images, with integrated host regressions and passing
skeleton source policy. There are no remaining M0 blockers from this review.

BOOT-4K, BOOT-STATIC, BOOT-ABORT and BOOT-UNSAFE remain explicit, binding exceptions
(`HACKS.md:17–50`). This accepts their M0 use, not their extension: advance the
milestone and resolve the applicable obligations at the documented M1 boundary
before allocator/new-driver/SMP/runtime consumers. No strict all-mapping 4KiB,
component recovery, performance parity, native browser, networking, desktop,
IME or clipboard acceptance is implied. ADR-0001–0004 retain the constrained
bootstrap interpretation recorded in the original policy review; their future
runtime claims are not certified here. ADR-0006 is outside this decision.
