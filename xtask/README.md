# System build and verification

Choose a machine from `scripts/machines.json`. Build once, then run the
published desktop in QEMU on the same runner.

```sh
scripts/remote.sh build --machine mind
scripts/remote.sh run --machine mind --timeout 120
scripts/remote.sh build --machine spark-3
scripts/remote.sh run --machine spark-3
```

The machine inventory supplies the CPU architecture, runner and default
graphics device. On supported x86 hosts, `--gpu virtio`, `--gpu intel` and
`--gpu nvidia` select QEMU devices at run time. A VM can use hardware through
VFIO. The normal run starts the desktop, exercises the browser, verifies the
interaction and requests clean shutdown. Only a fully validated transaction
updates the persistent root selected by `system-root.json`.

Physical installation is a separate operation. `scripts/remote.sh deploy-physical
--machine mind --verify-only` checks the installation using the inventory's
ESP and ext4 paths. See [physical boot](../docs/physical-boot.md) for deployment.

The wrapper synchronizes sources to `~/Projects/AluminOS-build` on each runner,
preserving compiler caches and published images. The machine publisher prepares
the SDK and applications, then calls xtask to assemble the kernel, firmware,
boot modules and browser resources. The build records and verifies
`source-manifest.json`. Runtime diagnostics use the same system image. The
VM runner calls xtask's evidence validators on the resulting data.

Start diagnosis with `target/remote-evidence/<runner>/latest.json`. Follow its
links to `summary.md` and `summary.json` for the command, outcomes, timings,
errors and retained remote files. Check each guest's `outcome.json` for the
final validation result. Inspect `serial.log`, `serial-events.jsonl`,
`qmp.jsonl` and any `failure-state.json` alongside it.

## Desktop gateway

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
