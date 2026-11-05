# AluminOS

A desktop OS built from Rust components in one address space and one privilege
level. Native services use typed function calls and ownership transfer. The
system owns the retained scene graph, IME, clipboard and window policy. C/C++
applications are recompiled against a libc personality and native UI backends.

The current Ladybird port runs the GPU desktop on Mind with Mesa/NVK and Skia.
Current work completes native application integration, optimizes the A2000
720p120 path and broadens hardware video validation. Sustained 120 frames/s and
general media compatibility are not yet established.
See the [active goal](GOAL.md), [roadmap](ROADMAP.md),
[current engine recipe](toolchains/cxx/current/README.md) and
[A2000 operating guide](docs/vfio-a2000.md).

Mind owns the physical A2000. Spark 2 builds native dependencies and runs short
x86/TCG checks; ARM/KVM checks run on the Sparks. Builds and executable tests stay
off the desktop, which is used for source changes, synchronization and Git.

Historical performance comparisons apply only to their recorded images and
workloads; they do not establish current-engine presentation performance.

From this checkout, with the documented SSH aliases:

```sh
./scripts/remote.sh test --target aarch64
./scripts/remote.sh test --target x86_64
./scripts/ci-matrix.sh
```

The scripts use persistent runner directories and Cargo/ccache caches, retain evidence and retrieve logs
under `target/remote-evidence`. The wrapper defaults to Spark2/3; an explicit
`--target aarch64 --runner spark-1` (or spark-2/spark-3) selects an authorized ARM
runner. Spark1 builds use two jobs. Required shell/audio/compiler/backend inputs
are explicit runner-local environment paths/settings and are forwarded literally;
the wrapper does not provision them. See [runner usage](docs/07-spark-runners.md).
Local runner invocation
is `cargo xtask test --target aarch64` on spark-3, or `--target x86_64` on spark-2.
The pinned toolchain and runner packages must already be installed. x86 now uses
the private, hash-pinned [deadline-capable QEMU build](board/qemu-q35/qemu-patches/README.md)
at `$HOME/qemu-tsc-deadline-invtsc` on the runner. Its executable and ROM directory are
copied, verified and retained per run; there is no fallback to distro TCG without
deadline support. ARM continues to use its installed QEMU/KVM. The `bench` command remains unimplemented and fails explicitly.

- [Goal and acceptance criteria](GOAL.md)
- [Architecture and implementation scope](ARCHITECTURE.md)
- [Temporary bootstrap limitations](HACKS.md)
- [Runner setup](docs/07-spark-runners.md)
- [Design background](docs/02-design-direction.md)
- [Porting layers](docs/05-porting-layers.md)
- [Original test-platform research](docs/06-test-platform-and-hardware-portability.md)

Older research and acceptance records describe their original revisions and
platforms. The current scope is in [GOAL.md](GOAL.md).
