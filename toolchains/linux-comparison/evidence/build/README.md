# Completed genuine native ARM Linux build

VM workspace: /home/aluminos/linux-comparison

Full build completed3479/3479, including genuine Qt Ladybird, all four content/
network/image/worker services and WebDriver. No parent benchmark/UI result is
claimed here. The parent restored the VM runtime profile after compiler release.

Primary records:

- vm/logs/attestation.json:19366 original source files checked, exactly7expected
  portable WebGL/font files changed; actual source before/after hashes, compiler
  commands, native CROSSOFF, source/tool identities and six ELF artifact hashes.
- vm/logs/build-identity.json: complete artifact/config identity and selected
  platform/standard-library difference.
- vm/config/CMakeCache.txt and CMakeSystem.cmake: Release/O3, no LTO, static
  engine, Qt GUI, WebGL OFF, real native aarch64 host/target; no forced CROSSOFF.
- vm/config/compile_commands.json.gz: full exact compile graph, deterministic
  gzip. Uncompressed hash is in attestation. vm/config/status and logs contain
  all75 resolved vcpkg packages/versions/features and download hashes.
- vm/logs/*-ldd.log and *runtime-ldd-unset.log: no missing runtime libraries;
  all six binaries checked with LD_LIBRARY_PATH explicitly unset. No private
  compiler library environment is needed at runtime.
- vm/logs/dpkg-final.log: signed Ubuntu package inventory; Qt6.4.2, GCC13.3
  libstdc++ development headers and libstdc++6 runtime14.2.0. Compiler remains
  private Clang19.1.1, different from AluminOS's freestanding libc++19.1.1.
- active-vm-recipe-match.json: local build/control/patch bytes match those
  actually attested inside the VM. Human documentation may be updated later.

Failed attempts are retained under vm/logs with exact command/status/output:
ANGLE lacked processor metadata in the custom chainload; Fontconfig exposed a
vcpkg-make empty-filter bug that installed real gperf under an unintended prefix;
stale main CMake cross metadata was reset while keeping dependency data; root
pkg-config was pinned to the real distro tool to find system LibDRM. One noop
chainload-triggered dependency rebuild was safely cancelled in its isolated
process group, then working dependency binaries were restored from local cache.
No source/compiler upgrade, stub or path-symlink workaround was used.
Correction: the retained compile commands select a later `-march=native`,
overriding the earlier ARMv8-A flag. This is not the same effective CPU baseline
as AluminOS; preserve this difference when interpreting performance.
Temporary compiler-identification ELF probes are retained remotely, not copied
as local artifacts; all focused failure text/cache records remain here.

Exact VM source/control/data stays in the build workspace. Staged tools/source
and copied read-only evidence also remain on Spark3 in
/home/crab/Projects/AluminOS-linux-comparison/build-staging.
No AluminOS source, archive or active lock was modified by this Linux build.
