# Isolated Linux VM build recipe

Parent provisions/controls the VM. No script launches QEMU or changes its CPU,
RAM, display, input or network settings. No Spark host package installation.

Staged Spark3 root:
/home/crab/Projects/AluminOS-linux-comparison/build-staging

Copy sources/, tools/ and recipe/ from that root to the verified VM workspace.
After parent confirms temporary8vCPU/32GiB and provides SSH authorization:

```
ALUMINOS_LINUX_VM_BUILD=1 python3 WORKSPACE/recipe/vm-build.py WORKSPACE
```

Only then does the recipe install signed Ubuntu prerequisites and compile.
Every command/status/output is retained in VM logs/, including failures.
Successful apt/bootstrap work is reused on a retry. Final identities include
compiler/source/vcpkg pins, cache/compile commands and genuine UI/service hashes.
SystemQt6.4/default Linuxlibstdc++ are intentional platform differences.

Source is exact197c851 archive SHA8016ade99c0cc7890da3ca3243a99ce7040930a6664e5228c0522f5363b4ab24.
Tool SHA/version/full copied-file inventory are retained in ../evidence/build.
Actual compiler ELF is LLVM19.1.1; its shared runtime dependencies must resolve
inside the VM, so the recipe installs their signed Ubuntu runtime packages
before invoking it. CMake3.30.5/Ninja are copied private executables.

The Release-only external vcpkg triplet pins baseline2fa7118fb2ce0c27ab73e08ab1991f4cb67af880,
static dependencies, native ARM Linux and the same private Clang. It does not
change the upstream manifest's Linux dependency filters. UI systemQt remains
dynamic. Maximum8compiler jobs, no concurrent compiler launched by this recipe.

webgl-cpu-portable.patch uses the accepted CPU guards from retained
accepted-webgl-cpu.patch, omitting all AluminOS native/backend/stage changes.
Its six files are the real LibWeb feature toggle/source filter, four Canvas
C++ files and genuine IDL generator. Consumer-visible Canvas header shape
requires conditional PUBLIC LADYBIRD_NO_WEBGL propagation on LibWeb. Profile
explicitly disables WebGL; no unused CMake flag or fabricated implementation.
Exact pristine-source patch dry-run with fuzz0 passes. Actual full Qt/services compilation passes. All six runtime binaries pass
AArch64 ELF/link checks with LD_LIBRARY_PATH explicitly unset. Failed attempts
are retained separately.

Parent owns visible VM benchmark interaction, restored1vCPU/2GiB measurement,
viewport960x668DPR1/CPU painter and final comparison. This recipe does not run
or modify Speedometer, inject observer JS or accept a screenshot as a score.

Concrete build fixes, retained separately:

* Compiler chainload includes the same-baseline stock vcpkg Linux toolchain.
  Merely choosing Clang omitted CMAKE_SYSTEM_PROCESSOR and broke ANGLE's real
  architecture probe. Official Linux setup also preserves native detection/PIC.
* Overlay ports/vcpkg-make changes exactly one empty-filter comparison to quote
  its value. With CMake3.30, an undefined unquoted argument was treated as a
  literal nonempty string, applying an empty regex and dropping all default
  configure options. Genuine gperf consequently installed under usr/local,
  breaking Fontconfig's expected host-tool path. The quoted comparison restores
  intended defaults; helper/gperf rebuild through vcpkg ABI tracking. No alias,
  stub or dependency version upgrade. Source before/after hashes and witness
  are retained separately from engine patches.
* Exact accepted derivative09 fontconfig-literal-family.patch is applied to
  stock FontPlugin only; parent supplies the matched font files/configuration.

## Completed build and handoff

VM workspace /home/aluminos/linux-comparison:

- build/bin/Ladybird:58eeb3257c57614000697e4c235818c86fd8279353f44e459f7720ed56ca1126
- build/bin/WebDriver:df49411ad917310903c2da359315b9c4cfee475f8fae41e75e0f5e580f06b881
- build/libexec/{WebContent,RequestServer,ImageDecoder,WebWorker}: all genuine
  required services; exact hashes and link closure in ../evidence/build.

All build processes finished; all six binaries resolve runtime libraries with
LD_LIBRARY_PATH unset. There is no private compiler environment requirement.
Parent launch uses the real desktop DISPLAY, FONTCONFIG_FILE=/res/fonts.conf
and --force-cpu-painting, with actual content viewport960x668/DPR1 and restored
1vCPU/2GiB. The source tree/resources/build libexec directory remain in place.
Parent owns launch, certificate route, real input/render verification and the
unchanged official benchmark; build/link success alone is not a result claim.
