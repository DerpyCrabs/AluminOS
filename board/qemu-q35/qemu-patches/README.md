# QEMU 8.2.2 system-TCG TSC deadline

Opt-in host implementation for ADR0012, on upstream
`11aa0b1ff115b86160c4d37e7c37e6a6b13b77ea` (annotated v8.2.2 tag
`03e36c72c2c44f9afb116858d5e7c92be66a32b1`). The release archive is pinned
by SHA-256 in `build.sh`; `series` specifies patch order and `SHA256SUMS`
pins the patches, build script and test sources.

Verified private Spark2 binary:

```
/home/crab/qemu-tsc-deadline/build/qemu-system-x86_64
SHA256 655a63746d92c64a1881969bdcc0ad87e59e8018af6310fda091664ab339389f
```

Use these exact platform options:

```
-L /home/crab/qemu-tsc-deadline/src/qemu-8.2.2/pc-bios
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
other hostnames. Default work root is `~/qemu-tsc-deadline`; override with
`QEMU_DEADLINE_ROOT`. It requires the existing compiler, clang/lld, Python
venv/pip, curl, rsync, patch, pkg-config, dpkg-deb and runtime libraries. It
uses **no apt, sudo or system install**. Missing development headers are
extracted from hash-pinned Ubuntu packages into a private sysroot; pinned
Meson/Ninja wheels are installed only into a private venv. Downloads fail
closed if a pinned artifact is unavailable or has the wrong hash.

The script reconstructs the verified release source, applies both patches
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

See [tests/README.md](tests/README.md), [retained provenance](proof/provenance.txt)
and [ADR0015](../../../adr/0015-tcg-tsc-deadline.md). Large binaries, source
archives and compiler outputs remain in the private Spark2 work directory.
