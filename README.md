# AluminOS

A desktop OS built from Rust components in one address space and one privilege
level. Native services use typed function calls and ownership transfer. The
system owns the retained scene graph, IME, clipboard and window policy. C/C++
applications are recompiled against a libc personality and native UI backends.

The goal is a windowed desktop running native Ladybird against a real host-served
HTTPS page, with system IME and clipboard, verified by one command on each target:

| Target | Board | Runner | Acceleration |
|---|---|---|---|
| aarch64 | QEMU virt | spark-3 | KVM |
| x86-64 | QEMU q35 | spark-2 | TCG |

**Current development and testing is ARM-only across three DGX Sparks.** See
[the active integration plan](docs/08-parallel-arm-integration.md) for the
Ladybird/EffectWeb shell, derp apps and platform work. Live shell/app acceptance
is still open. The x86 demonstration below is a historical checkpoint. Native
Ladybird now renders the real host HTTPS page in a desktop window. The fresh
one-command x86 demo passes: real HTTPS, visible system acute composition and
clipboard transfer of café between two browser textareas, then clean QMP quit.
This is a finite demo, not general browser or whole-goal acceptance; see
[the live roadmap](ROADMAP.md) and [the browser verifier contract](adr/0082-browser-end-to-end-verifier.md).

Run the demo from this checkout with the documented SSH aliases:

```sh
./scripts/remote.sh demo
```

On the provisioned Spark2 checkout, the equivalent command is `cargo xtask demo`.
Both default to the complete x86 browser verification pipeline (290-second guest
deadline), including HTTPS, system composition/clipboard, viewport resize and
restoration, screenshots and clean teardown. They reject ARM/all and any other
image case; ARM demo work remains suspended. The explicit
`test --target x86_64 --case browser --timeout 290` route remains available.

No Linux guest performance comparison has been implemented or claimed.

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

Older research includes real-hardware and Linux-VM plans that are outside the
current phase. The scope override at the top of `GOAL.md` takes precedence.
