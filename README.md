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

**Current implementation renders retained desktop panels on both targets.**
Boot checks also exercise owned 4 KiB mappings, physical RAM allocation/reuse,
RAM filesystem operations, component panic cleanup and fresh restarts. Interactive
input, native Ladybird, networking, IME and clipboard remain unfinished; see
[the live roadmap](ROADMAP.md).
No Linux guest performance comparison has been implemented or claimed.

From this checkout, with the documented SSH aliases:

```sh
./scripts/remote.sh test --target aarch64
./scripts/remote.sh test --target x86_64
./scripts/ci-matrix.sh
```

The scripts use dedicated runner directories, retain evidence and retrieve logs
under `target/remote-evidence`. They never use spark-1. Local runner invocation
is `cargo xtask test --target aarch64` on spark-3, or `--target x86_64` on spark-2.
The pinned toolchain and runner packages must already be installed. x86 now uses
the private, hash-pinned [deadline-capable QEMU build](board/qemu-q35/qemu-patches/README.md)
at `$HOME/qemu-tsc-deadline-invtsc` on the runner. Its executable and ROM directory are
copied, verified and retained per run; there is no fallback to distro TCG without
deadline support. ARM continues to use its installed QEMU/KVM. Unimplemented
`demo` and `bench` commands fail explicitly.

- [Goal and acceptance criteria](GOAL.md)
- [Architecture and implementation scope](ARCHITECTURE.md)
- [Temporary bootstrap limitations](HACKS.md)
- [Runner setup](docs/07-spark-runners.md)
- [Design background](docs/02-design-direction.md)
- [Porting layers](docs/05-porting-layers.md)
- [Original test-platform research](docs/06-test-platform-and-hardware-portability.md)

Older research includes real-hardware and Linux-VM plans that are outside the
current phase. The scope override at the top of `GOAL.md` takes precedence.
