# Build and execution runners

`scripts/remote.sh` is the shared entry point. Hardware inventory lives in
`scripts/machines.json`; application selection does not select a different kernel.

| Machine | CPU ABI | Graphics |
| --- | --- | --- |
| mind | x86_64 | NVIDIA A2000 through VFIO |
| spark-1, spark-2, spark-3 | aarch64 | CPU/Skia rendering, virtio-gpu 2D scanout |

The Sparks run ARM guests through KVM. They are ARM development machines, not
x86 emulation substitutes for Mind. Spark 1 also runs personal services; preserve
those services and use bounded build concurrency.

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
