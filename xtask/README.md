# Initial host harness

Run host build/test work on spark-2 or spark-3, with `~/.cargo/bin` on PATH.
Both boards may run on either approved Spark. The primary allocation is ARM on
spark-3 and x86 on spark-2. Nothing accesses spark-1 or real hardware.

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

From the desktop, `scripts/remote.sh test --target all` independently syncs and
runs each target on its primary runner. `scripts/ci-matrix.sh` runs host tests
and the boot matrix. No cross-runner SSH setup is needed. Each invocation gets a
fresh `~/Projects/AluminOS-runs/run.XXXXXXXX` directory; no rsync deletion occurs.
Remote trees are retained for inspection. Session logs and boot evidence are
copied to `target/remote-evidence`, excluding writable VARS copies (retained on
the runner).

Prerequisites: the pinned Rust toolchain and freestanding targets, QEMU 8.2
machine support, AAVMF/OVMF matching dependencies.txt, curl, tar, sha256sum,
Python 3, rsync and SSH. The harness does not install packages. Dependencies are
verified by SHA-256 before use; Cargo uses the workspace lockfile.

The kernel package/binary is `aluminos-kernel`. Its build script selects the
architecture linker script; `.cargo/config.toml` supplies static relocation
settings. Each invocation creates `target/xtask/logs/run-<time>-<pid>/`. Build outputs
are its private `build/<arch>/<pass|fail>/fat/`, containing
`EFI/BOOT/BOOT{AA64|X64}.EFI`, `limine.conf`, and `kernel`. Fail images use the
kernel `test-fail` feature in a separate Cargo target directory. The compiler
reads a private `source/` snapshot, with read-only files and exact per-file
SHA-256 hashes in `source-manifest.json`; the manifest is checked again after
each build. Snapshot exclusions are root `.git`, `target`, `.venv`,
`__pycache__`, and generated `*.pyc` files. Nested directories with those names
remain source inputs. Symlinks and special files fail snapshot creation.
Limine downloads and extraction also live under this private source root.
Thus concurrent invocations share neither Cargo outputs nor extracted EFI nor
FAT images. FAT files become read-only before boot and are never reused.

Each boot has its own timestamped log directory and writable firmware VARS.
`serial.log`, `qemu.stderr.log`, `command.txt`, `qemu-version.txt`,
`firmware.sha256`, `qmp.jsonl`, and `result.txt` preserve evidence.
Each boot also receives `image.sha256` (kernel, EFI, config), the exact
`source-manifest.json`, `build-command.txt`, and `provenance.txt` (Rust/C tool
versions, harness executable hash, host identity and build environment).
Remote evidence retrieval excludes `source/`, `build/`, and `VARS.fd`; full
snapshots and artifacts remain on the runner. x86 additionally retains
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
