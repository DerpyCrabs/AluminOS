# Static runtime evidence, Spark 2, 2026-10-26

Real mlibc libc.a and compiler-rt builtins on both native targets. See
[ADR 0018](../../../../adr/0018-libc-runtime.md) and
[personality C FFI contract](../../../../personality/libc/RUNTIME-ABI.md).

- `runtime-before.log`: full-runtime configuration failure before implementation.
- `*/libc.log`, `*/builtins.log`: real builds, bounded to eight jobs.
- `*/archives.json`: actual size/SHA256/member architecture for all seven archives.
- `*/link-command.json`, `link.log`, `link.status`: actual LLD exit 1, no ignored
  undefined symbols; all AK/Core objects retained, static dependencies selected.
- `*/native-imports.txt`: legacy filename for the 108 **personality adapter C FFI**
  imports. These must not be implemented as POSIX kernel services.
- `*/remaining-runtime.txt`: empty; no other unresolved symbol in that closure.
- `*/undefined-required.txt`, `undefined-weak.txt`: broader whole-archive nm
  inventory, including unused loader/unwinder/architecture helpers and linker
  metadata; not equivalent to the selected link's imports.
- `*/abi-*`, `runtime-*.log`, `contracts.txt`: preserved public ABI, positive and
  deliberately failing Linux-macro checks; no runtime execution.
- `*/tcb-layout.json`: fields extracted from actual compiled upstream TCB layout.
- `*/tls-layout-*`: genuine standalone TLS fixture linked without mock imports,
  never executed. Demonstrates alignment-sensitive TP offsets, not TLS startup.

Build paths are absolute runner provenance, not paths expected on the checkout
machine. Binary archives/objects, fixture ELF and verbose per-archive nm dumps
remain in the isolated runner workspace; the reproducible audit regenerates them.
A successful audit means the expected failing-link boundary was verified.
