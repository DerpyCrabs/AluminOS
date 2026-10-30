# QEMU 8.2.2 system-TCG TSC deadline

Opt-in host implementation for ADR0012, on upstream
`11aa0b1ff115b86160c4d37e7c37e6a6b13b77ea` (annotated v8.2.2 tag
`03e36c72c2c44f9afb116858d5e7c92be66a32b1`). The release archive is pinned
by SHA-256 in `build.sh`; `series` specifies patch order and `SHA256SUMS`
pins the patches, build script and test sources.

Current invariant-TSC-corrected Spark2 binary (patches 0001–0003):

```
/home/crab/qemu-tsc-deadline-invtsc/build/qemu-system-x86_64
SHA256 f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d
```

Use these exact platform options:

```
-L /home/crab/qemu-tsc-deadline-invtsc/src/qemu-8.2.2/pc-bios
-machine pc-q35-8.2
-accel tcg
-smp 1
-cpu Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce
```

`acpi=on` remains the machine default. Pixman, standard VGA and VNC are built
in. The parent must integrate binary selection/hash enforcement and its
existing firmware/device fixtures; this package does not modify the AluminOS
kernel, harness, dependency manifest or policy. The CPL0/Linux proof uses
bundled SeaBIOS, not the parent's OVMF fixture, so it does not replace that
integration gate.

The feature is off by default. Normal system-TCG feature filtering remains in
place without the additional opt-in property. Feature-absent deadline MSR
access now correctly raises #GP (the deliberate exception to old unknown-MSR
ignore/zero behavior). KVM/HVF implementation paths are unchanged. This is
emulated hardware time, not cycle-accurate processor performance.

## Build privately on Spark2 or Spark3

Copy this directory to the runner and execute `bash build.sh`. It refuses all
other hostnames. Default work root is `~/qemu-tsc-deadline-invtsc`; override with
`QEMU_DEADLINE_ROOT`. It requires the existing compiler, clang/lld, Python
venv/pip, curl, rsync, patch, pkg-config, dpkg-deb and runtime libraries. It
uses **no apt, sudo or system install**. Missing development headers are
extracted from hash-pinned Ubuntu packages into a private sysroot; pinned
Meson/Ninja wheels are installed only into a private venv. Downloads fail
closed if a pinned artifact is unavailable or has the wrong hash.

The script reconstructs the verified release source, applies all three patches
with zero fuzz, builds patched and unpatched binaries with matching options,
compiles the freestanding guests, and executes the finite focused tests.
It records compiler versions, configuration, archive/package/patch/firmware/
guest/binary hashes and runtime library versions in `proof/provenance.txt`.
Build output has absolute debug paths: a different build root/toolchain need
not produce the accepted binary hash. Pin the recorded artifact for integration;
do not silently accept a newly built different hash.

`tests/linux.sh` additionally verifies the pinned Linux image and builds the
minimal initrd. The pinned image is retained on Spark2 at
`downloads/linux-bzImage` (copied read-only from Spark3's pre-existing
`/tmp/x86-bzImage`). This is an artifact pin, not a claim of a reproducible
Linux kernel build or an upstream Linux source audit. The script fails if that
image is absent/different. Linux timer code is unmodified; the custom `/init`
only mounts proc/sysfs, reads the clockevent/interrupt counters, sleeps and
powers off.

See [tests/README.md](tests/README.md), [current provenance](proof-invtsc/provenance.txt)
and [ADR0015](../../../adr/0015-tcg-tsc-deadline.md). Large binaries, source
archives and compiler outputs remain in the private Spark2 work directory.

## Invariant-TSC correction

The first frozen implementation (hash `655a6374…`, still retained at the original
`/home/crab/qemu-tsc-deadline/` root) lacked CPUID.80000007H:EDX[8]. AluminOS
correctly rejected it before enabling its deadline backend. Patch 0003 fixes
only opt-in capability advertisement for the already invariant virtual 1 GHz
clock and adds the complete capability predicate to the CPL0 guest. CPU options
are unchanged; adding a guest-specific workaround or relaxing kernel checks is
unnecessary. The default/off feature mask is unchanged.

Original patches 0001/0002 and `proof/` are preserved. `proof-invtsc/` contains
red-on-frozen / green-on-candidate evidence, the repeated focused deadline tests
and Linux verification on the exact new binary. The private candidate was built
with `ninja -j8` (including C++ compilation), without writing to the original
root. The build script now uses eight jobs and defaults to the new root. Its
focused regression requires a copy of the frozen hash; `QEMU_FROZEN_BINARY`
can locate that baseline when it is not at its original Spark2 path.

## Goal1c four-CPU candidate

Optional `0005-explicit-four-cpu-deadline.patch` applies to the preserved
network/header closure (binary `6ad09891…`), not to the historical three-patch
series. Run `bash board/qemu-q35/qemu-patches/build-smp.sh` from a synced repo
on spark-2. It requires a new `/home/crab/qemu-tsc-deadline-smp` root and the
existing verified `qemu-tsc-deadline-net-header` installation. Source inventory
uses the established `toolchains/qemu/net-header/inventory.py`; staged drivers
may supply its location through `QEMU_SOURCE_INVENTORY`. Old/new inventories,
configuration and compiler provenance stay in the candidate's `proof/` directory.

Built candidate SHA256:
`588251a9f278946869b9f74f7a65854c377f86021cf244fb9a389ed657ecb37c`.
Only explicit SMP profiles select it; the old one-CPU pins stay unchanged.
Use `tcg-tsc-deadline-smp=on` alongside the existing deadline CPU properties,
`-accel tcg,thread=single` and `-smp 4`. Any other CPU/maxcpu count with this
property fails closed. x2APIC and icount remain unavailable in this pinned TCG
implementation. Kernel interleaving tests therefore must use deliberate yields.

Reproduce the launch-policy checks with:

```sh
python3 board/qemu-q35/qemu-patches/tests/smp-launch.py \
  --candidate /home/crab/qemu-tsc-deadline-smp/build/qemu-system-x86_64 \
  --baseline /home/crab/qemu-tsc-deadline-net-header/build/qemu-system-x86_64 \
  --output target/qemu-smp-launch-policy
```

The output directory must be new. Retained successful run:
`spark-2:/home/crab/qemu-tsc-deadline-smp/proof/launch-policy-01/` (11 cases).
Actual kernel four-CPU delivery is a distinct gate documented under
`tests/runtime-performance/smp/x86/`; a paused QMP launch does not establish it.
