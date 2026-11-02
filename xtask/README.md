# Build and test harness

Build on spark-1, spark-2 or spark-3, with `~/.cargo/bin` on PATH.
ARM guests run under KVM on a Spark; native x86 checks run on mind.
Preserve existing personal services. No real hardware is used.

The local desktop client uses `https_fixture.py serve_desktop_client <tls-dir>`
as a **host gateway** from the native app's authenticated `https://aluminos.test`
alias to the existing server selected by `ALUMINOS_APP_SERVER` (default
`http://127.0.0.1:3001`). HTTP and HTTPS origins support a hostname or IP and an
optional port; credentials, paths, queries and fragments are rejected. HTTPS
uses the host's default certificate trust and verifies the server hostname.
This mode starts no application backend and is not a guest-owned server.
The separate `serve_desktop_media` acceptance fixture still requires the
explicit loopback `ALUMINOS_DERP_ORIGIN=http://127.0.0.1:31983` contract.
Run its gateway regressions with `python3 xtask/test_desktop_client_gateway.py`.

```
cargo xtask build --target aarch64|x86_64|all
cargo xtask test --target aarch64|x86_64|all --timeout 120
```

From the desktop, `scripts/remote.sh` updates the persistent
`~/Projects/AluminOS-build` tree on the selected runner using rsync. Deleted
sources are removed; `target/` and compiler caches are preserved. SSH connections
are reused. ARM defaults to spark-3, x86 cross-builds to spark-2, and x86 host
checks to mind. Native x86 VM checks use the existing authenticated KVM runners
in `tests/x86-platform/` against the built image. The general xtask guest launcher
still describes the Spark emulator contracts; it is not a native mind launcher.

Builds share Cargo outputs and authenticated native inputs. The wrapper serializes
its sync/run pairs from this checkout; xtask serializes shared build outputs.
Only the current invocation's results are retrieved into `target/remote-evidence`;
unchanged emulator binaries, firmware, native libraries and build directories stay
on the runner. Retrieval errors fail the command instead of silently losing logs.

Prerequisites: the pinned Rust toolchain and freestanding targets, QEMU 8.2
machine support, AAVMF/OVMF matching dependencies.txt, curl, tar, sha256sum,
Python 3, rsync, SSH and ccache (for the shell/derp C++ compilation). The harness does not install packages. Dependencies are
verified by SHA-256 before use; Cargo uses the workspace lockfile.

The kernel package/binary is `aluminos-kernel`. Its build script selects the
architecture linker script; `.cargo/config.toml` supplies static relocation
settings. Each invocation creates `target/xtask/logs/run-<time>-<pid>/`. Build outputs
are its private `build/<arch>/<pass|fail>/fat/`, containing
`EFI/BOOT/BOOT{AA64|X64}.EFI`, `limine.conf`, and `kernel`. Fail images use the
kernel `test-fail` feature. All cases use the checkout's `target/`: Cargo tracks
features, architecture, compiler and flags. Compilation reads the persistent
checkout; `source-manifest.json` records the bytes and is verified after the build.
The invocation's `source/` is a reference to that live checkout, not a frozen copy.
Consumers must compare hashes when inspecting an older run after source edits.
Limine and native inputs are cached under `target/xtask/`. Native input validation
still runs, but unchanged archives and metadata keep their timestamps.
C++ compilation uses ccache with compiler-content validation. FAT files become
read-only before boot; each VM gets its own writable firmware variables and disks.

Pinned QEMU executables, firmware CODE, pristine VARS templates and ROMs are
verified and reused under `target/xtask/vm-inputs/`. A changed source/cache identity
invalidates its receipt; source bytes must still match their dependency pin.
The default suite groups four post-activation memory faults into one `memory-post`
image, with separate fault/restoration evidence per case. Pre-activation rejection
cases still boot separately. Guest evidence validators share one Python process
and one serial read; `validation.json` records each check's duration and error.

Each boot has its own timestamped log directory and writable firmware VARS.
`serial.log`, `qemu.stderr.log`, `command.txt`, `qemu-version.txt`,
`firmware.sha256`, `qmp.jsonl`, and `result.txt` preserve evidence.
Each boot also receives `image.sha256` (kernel, EFI, config), the exact
`source-manifest.json`, `build-command.txt`, and `provenance.txt` (Rust/C tool
versions, harness executable hash, host identity and build environment).
Large build inputs remain on the runner; result logs and manifests are retrieved. x86 additionally retains
the injected SPCR and its matching UART arguments from the board-owned fixture.
The timeout kills and reaps only the spawned QEMU child.

A result requires exactly one whole-line marker, no opposite marker, and the
matching board exit: x86 PASS=33 / FAIL=35; ARM PASS or FAIL=0 plus exactly one
QMP `SHUTDOWN` with reason `guest-shutdown`, with no reset/panic/crash event.
QEMU starts paused until QMP negotiation completes. A synchronous nonblocking
socket pump collects structured JSON events alongside the process deadline;
missing/malformed QMP, host quit, reset or crash cannot certify ARM shutdown. Deliberate FAIL is
an expected negative control, not a successful kernel test. Timeout, malformed
or duplicate results, missing results and wrong exits fail the harness.

This is M0 infrastructure, not the full GOAL.md test suite. Demo and benchmarks
are unimplemented and return errors. The host-test action runs xtask, ACPI, serial, SPCR, snapshot and architecture
policy regression suites plus the architecture checker. The narrow ignored
`real_qemu_negotiates_and_remains_bounded` xtask test exercises QMP against
installed QEMU without building or booting a kernel.

Automated VM launches explicitly disable the EDK2 boot wait with
`-boot menu=on,splash-time=0`; `menu=off` alone retains the firmware default.
QMP negotiation and replies wake on socket readiness. Per-invocation and
per-guest `timings.json` record sequential monotonic phases, including guest
execution and result verification. See `tests/build-pipeline/README.md` for
measured results and retained experiments.

For agent diagnosis, start with `target/remote-evidence/<runner>/latest.json`.
The linked report combines final outcomes, phase timings, errors and artifact
paths; raw logs remain authoritative. `outcome.json` includes all validators,
while `result.txt` may be intermediate. Serial receipt timestamps and failure
process/QMP state are captured automatically. Source manifests reuse unchanged
file digests by filesystem identity/mtime/ctime; cache corruption or changed
metadata forces rehashing. See `tests/build-pipeline/README.md` for the policy,
regression coverage and measurements.
