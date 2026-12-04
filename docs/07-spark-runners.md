# Build and execution runners

`scripts/remote.sh` is the shared entry point. Hardware inventory lives in
`scripts/machines.json`; application selection does not select a different kernel.

| Machine | CPU ABI | Graphics and role |
| --- | --- | --- |
| mind | x86_64 | Intel Core Ultra 7 255H iGPU via VFIO or bare metal, optional NVIDIA A2000 via VFIO |
| spark-3 | aarch64 | The ONLY permitted ARM development runner and physical Mind journal/supervision host |

> **Do not use `spark-1` or `spark-2`**: `spark-1` runs personal services and `spark-2` runs an LLM that requires 100% of system RAM. Never run builds, tests, or VMs on either host.

The Sparks run ARM guests through KVM with CPU/Skia rendering and virtio-gpu 2D scanout.
For Wi-Fi deployment to Mind's internal disk, follow the [physical boot runbook](physical-boot.md).

Build with `scripts/remote.sh build --machine NAME`. Run the published system with
`scripts/remote.sh run --machine NAME --case browser`. The `browser-nvidia` spelling
is a compatibility alias for the browser application, not another image.

Images, caches and persistent root transactions stay on the selected runner.
Local reports are collected under `target/remote-evidence/NAME/`; raw disks stay
at the remote paths in the reports. Read `latest.json` and its linked report
before repeating a failed run.

A successful build is not a successful system test. Completion requires the same
changed sources to pass the affected full workflow on Mind and a Spark, including
host validation and normal shutdown. See `AGENTS.md` for the completion rule.
