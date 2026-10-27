# Native browser archive evidence — 2026-10-26

All target builds, syntax checks and tests ran only on Spark 2 (`spark-a862`),
in `/home/crab/Projects/AluminOS-cxx-entry`, at most eight build jobs. No target
executable, QEMU, local build, agent or commit was used. No new downloads.

Both architectures now contain 25 Ladybird archives plus 49 dependency archives.
LibWeb contains 2,139 genuine target objects. The native LibWebView profile has
eight objects: Engine, CoreLoop, EventLoop, NativeView, ImageCodec, and upstream
FontPlugin, CookieJar, StorageJar. Native Requests has two objects. This is the
in-process frontend profile, not the original helper-process LibWebView build.

- `archive-before.log`: original red check, genuine browser archives absent.
- `aarch64-frontend-before.log`: actual native frontend compile failures before
  fixing the GC initialize overload and removing CookieJar's endpoint dependency.
- `aarch64-audit-before/`: first strict whole-archive link, exposing retained
  serializers, selected-file fd ownership, missing color formatter and WebSocket
  backend symbols. Those are resolved by the recorded source changes/gates.
- `aarch64-noipc.log`, `aarch64-final.log`, `core-loop-before.log`: incremental
  AArch64 builds. Despite its exploratory name, `core-loop-before.log` is a
  successful build of the final CoreLoop/Engine addition and both archives.
- `x86_64-final.log`: full x86_64 archive build. `x86_64-core-loop.log` records the
  final CoreLoop/Engine addition and rebuilt archives.
- `aarch64-web-first.log` / `aarch64-web.log`: earlier full-Web compile produced
  its archive, followed by a shell parsing failure because the recipe file was
  replaced during that exploratory run. These logs are **not** passing command
  evidence. Later clean invocations above completed successfully.
- `<arch>-audit/archives.json`: every current archive's native ELF machine,
  member count, bytes and SHA256. Links and exact command JSON/status files use
  `--whole-archive`, `--no-undefined`, no section GC or undefined suppression.
  Both architectures leave 108 personality imports plus four (Web) or nine
  (native frontend) browser imports. `*-remaining.txt` is empty. The links still
  intentionally exit 1; they are not executable-runtime success.
- `<arch>-check.log`: actual archive member/symbol checks; no `IPC::` symbols in
  either archive, real engine initialization/Page painting/Core timer symbols,
  and precisely the expected failing-link inventories.
- `interaction-abi.log`: native C and C++ FFI declaration/layout checks for both
  targets against their real sysroots. No Rust String/Vec layout is exposed.
- `owned-task-test.log`: Linux **host-only** test on Spark 2 of production capture
  move/destruction: deferred construction, cancel/destroy, run then release. The
  fixture is not linked into any target library. It does not test target services,
  timer scheduling, network operations, DOM edits or keyboard input.
- `patch-reconstruction.log`: ten trees reconstruct from pinned cached archives
  plus ordered exact patches and match the working upstream files byte for byte.
- `prepare.log`: idempotent preparation/source reuse, without bootstrapping over
  the patched tree. `codec-idempotence.log` additionally verifies unchanged codec
  output bytes and mtimes. `syntax.log` checks the edited recipe syntax remotely.
- `source-provenance.json`: original provisional Ladybird commit, LLVM version,
  all five dependency lock digests, native patch, first-party adapter and extracted
  codec digests. `log-index.json` hashes the complete remote evidence files.

Original source/dependency URLs, SHA256 pins and licenses remain in the existing
artifact locks and earlier evidence. The codec retains BSD-2-Clause notices and
the engine structured-clone algorithm; its byte values are web semantics, not
native service serialization. No LibIPC target, host target library, shared
loader, fake backend/archive or success stub was substituted.

See [native handoff](../../../../personality/libc/BROWSER-NATIVE.md) and
[ADR 0027](../../../../adr/0027-native-browser-bindings.md). Real runtime services,
TLS/startup, thread execution, fonts/resources and system edit application remain
parent integration work. These artifacts do not prove a running browser.
