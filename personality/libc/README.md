# AluminOS C/C++ libc personality

This personality supplies the C/C++ ABI used by the current Ladybird port above
native OS services. Use [the current engine recipe](../../toolchains/cxx/current/README.md)
for SDK construction, source pins, engine packaging and deployment. The earlier
compile-only archive milestone is retired; it is not the current runtime status.

Contracts and implementation entry points:

- [Runtime ABI](RUNTIME-ABI.md): personality boundary and native service contract.
- [Browser integration](BROWSER-NATIVE.md): browser service handoff.
- [Typed service seams](BROWSER-SERVICES.md): service ownership and communication.
- `runtime/` and `../libc/thread-runtime/`: native runtime and threading adapters.
- `sysdeps/aluminos/`: mlibc platform integration.

C library constants and structures belong to the personality ABI. Native services
retain their typed contracts; foreign descriptor, process and IPC conventions
must not become native OS interfaces merely because an upstream library uses
them. Build and executable verification run only on Mind/Spark through the
normal runner workflow.

Keep original source locks, upstream licenses and individual incorporated
notices. Ladybird uses BSD-2-Clause, mlibc MIT with incorporated notices, and
LLVM Apache-2.0 with LLVM exceptions. Current dependency pins and package
verification live in the current engine recipe; historical locks and retained
compile evidence do not select the production engine.
