# AluminOS

A desktop OS built from Rust components in one address space and one privilege
level. Native services use typed function calls and ownership transfer. The
system owns the retained scene graph, IME, clipboard and window policy. C/C++
applications are recompiled against a libc personality and native UI backends.

DerpBird `032f4b1c8cc` replaces Ladybird as the embedded browser. Its native
application and WebUI personality live in [apps/derpbird](apps/derpbird) and
[personality/derpbird-webui](personality/derpbird-webui).

Mesa 27 provides native Vulkan and Vulkan Video through NVK on the NVIDIA RTX
A2000 and ANV on the Intel Core Ultra 7 255H. The Intel path uses GuC, HDMI
scanout and the VCS0 video engine. The system runs vkQuake and provides a native
HDA and USB audio mixer, NVMe storage and four-CPU SMP on x86_64 and aarch64.

Mind is the x86_64 runner with the physical NVIDIA and Intel GPUs. Spark 1, 2
and 3 are aarch64 runners with virtual graphics. Each architecture builds one
complete kernel image. `--machine` selects the runner and its architecture,
and `run --case` selects an application at runtime.

## Build and verify

Run the fast source policy check locally. The shared wrapper runs builds,
executable tests and VMs remotely, reuses build caches and retrieves evidence
under `target/remote-evidence/`.

```sh
python3 -B scripts/arch-check.py
./scripts/remote.sh build --machine mind
./scripts/remote.sh build --machine spark-3
./scripts/remote.sh run --machine mind --case browser
./scripts/remote.sh run --machine mind --gpu intel --case vkquake
./scripts/remote.sh host-test --target x86_64
./scripts/remote.sh system-check --machine mind
```

For a one-shot bare-metal boot on Mind, use `./scripts/remote.sh deploy-physical --machine mind --ext4 /dev/nvme0n1p4 --bootnext 0006`. See the [physical boot runbook](docs/physical-boot.md) for staging, supervision and recovery.

Append `--filter PATTERN` to the host-test command to run matching tests.

See the [current engine recipe](toolchains/cxx/current/README.md),
[A2000 operating guide](docs/vfio-a2000.md) and [roadmap](ROADMAP.md).

- [Goal and acceptance criteria](GOAL.md)
- [Architecture and implementation scope](ARCHITECTURE.md)
- [Temporary bootstrap limitations](HACKS.md)
- [Runner setup](docs/07-spark-runners.md)
- [Design background](docs/02-design-direction.md)
- [Porting layers](docs/05-porting-layers.md)
- [Original test-platform research](docs/06-test-platform-and-hardware-portability.md)

Older research and acceptance records describe their original revisions and
platforms. The current scope is in [GOAL.md](GOAL.md).
