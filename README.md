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

**Current implementation is a bootstrap self-test, not a desktop or browser.**
Limine hands off to Rust; uACPI discovers tables and the serial console; separate
passing/failing images exercise serial result and guest termination handling.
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
The pinned toolchain and runner packages must already be installed. Unimplemented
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
