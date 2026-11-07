# Ladybird build entry points

The production browser uses the pinned current engine in
[current/README.md](current/README.md). That recipe owns source preparation,
SDK construction, engine packaging and deployment. The January browser is
replaced; historical compile recipes are not an alternative engine selector.

Build and run through `scripts/remote.sh` on Mind/Spark. CPU integration on
Spark and A2000 VFIO on Mind have separate launch contracts; see
[repository instructions](../../AGENTS.md). Verify the engine revision in guest
startup evidence, not by the name or timestamp of a build directory.

Native service and personality contracts are described in
[the browser handoff](../../personality/libc/BROWSER-NATIVE.md) and
[the runtime ABI](../../personality/libc/RUNTIME-ABI.md).
Historical compile-only results remain in retained evidence and Git history;
they do not describe the current browser's capabilities or deployment state.

Shared native dependencies are built by `toolchains/cxx/dependencies.sh`;
engine sources and Skia adapters are built and packaged only by `current/`.
Retired recipes and their raw evidence were moved to ignored
`target/retired-january-engine/`; Git history also preserves their sources.
