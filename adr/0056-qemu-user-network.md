# ADR-0056: Network-only QEMU derivative with pinned real libslirp

Status: **host build and bounded paused startup proof complete**, 2026-10-26.
Parent owns network-only pin selection and OVMF/AluminOS acceptance.

## Cause and decision

The ADR0015 invariant-TSC executable rejects `-netdev user,id=net0` with
`network backend 'user' is not compiled into this binary`. The first failing
AluminOS run `/home/crab/Projects/AluminOS-runs/run.tY9hcEfe` is preserved;
full before/after content and symlink inventories are identical.

Build a separate QEMU derivative on Spark2 (`spark-a862`) with real libslirp
explicitly enabled. Preserve QEMU 8.2.2, all three existing deadline/invariant-TSC
patches, the exact v3 CPU model and all old artifacts. Implementation is contained
in [toolchains/qemu/slirp](../toolchains/qemu/slirp/README.md). No kernel, parent
pin, firmware or launch-contract edits belong to this change. The parent selects
this new installation only for `ImageCase::Network`; v2 cases keep the old pin.

## Frozen artifacts

New root: `/home/crab/qemu-tsc-deadline-slirp`.

New executable: `/home/crab/qemu-tsc-deadline-slirp/build/qemu-system-x86_64`.
SHA-256: `a958341cffa899c9303db4891598f8e84c823544e6131e2a4cb46a8178517072`.
An identical read-only copy is retained in `output/qemu-system-x86_64`.

New resource path: `/home/crab/qemu-tsc-deadline-slirp/src/qemu-8.2.2/pc-bios`.
The complete parent-format ROM manifest is unchanged:
`ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`.
No new ROM pin or firmware identity is needed.

Old executable remains `/home/crab/qemu-tsc-deadline-invtsc/build/qemu-system-x86_64`,
SHA-256 `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`.
Its complete source/resource inventory also remains unchanged.

## Source and build identity

Upstream v8.2.2 commit: `11aa0b1ff115b86160c4d37e7c37e6a6b13b77ea`.
Release archive SHA-256:
`847346c1b82c1a54b2c38f6edbd85549edeb17430b7d4d3da12620e2962bc4f3`.
Ordered patches, unchanged from ADR0015:

1. `0001-system-tcg-tsc-deadline.patch`: `458db9a9024bfba892107b688a460c15e89188fa383caf87ba7d48578c376770`.
2. `0002-tsc-deadline-tests.patch`: `23cde762bf1d02d834fae7f1ad84ece71936324bffa095f218606f1d4c6504b1`.
3. `0003-opt-in-invariant-tsc.patch`: `5f60d041e065fda464cd06f74261d6afef1f3ae7630f267ef7d075b8d4438031`.

The exact already-resolved dtc subproject is copied from the old source;
revision `b6910bec11614980a21e46fbccc35934b671bd81`. The reconstructed patched
source matches **all 74,996 non-bytecode files** of the old source both before
and after building. Only generated `__pycache__` files are excluded from this
comparison; full inventories retain them. There are no deadline, CPUID, CPU,
clock, device or other QEMU source changes.

Configure arguments retain the prior set and append `--enable-slirp`:

```text
--target-list=x86_64-softmmu --disable-werror --disable-docs
--disable-gtk --disable-sdl --enable-vnc --disable-opengl
--enable-pixman --disable-tools --disable-guest-agent --enable-slirp
```

GCC 13.3.0, private Meson 1.2.3 and Ninja 1.13.2 are retained; the sole target
is built using `ninja -j8 qemu-system-x86_64`. No local builds/tests, other hosts,
additional agents or guest execution were used. Configuration additionally
finds the now-installed `/usr/bin/iasl`; its `CONFIG_IASL` macro is consumed by
`tests/qtest/bios-tables-test.c`, which is not built/run here. The only other
`config-host.h` change is `CONFIG_SLIRP` becoming defined.

## libslirp provenance and linkage

Ubuntu arm64 binary packages from noble-updates, source package `libslirp`,
version **4.7.0-1ubuntu3.1** (library upstream version 4.7.0):

- `libslirp-dev_4.7.0-1ubuntu3.1_arm64.deb`, SHA-256
  `2e0b8792b7164e18d30a7bc5a9fb9b823882ae40e46b06282bd2af17d3f5c832`.
- `libslirp0_4.7.0-1ubuntu3.1_arm64.deb`, SHA-256
  `57cdfe5bfbd6c63813bd47b2a7880a9503bee3e80c4f5ac305ea4616557f6030`.

Both exact packages are retained under the new root's `downloads/` and extracted
privately under `sysroot/`; no apt installation or sudo was necessary.
The development package's `libslirp.a`, SHA-256
`7e0af01f606c4aa66a0cd13ae1c8dc44cab69c502ba27553bd714140ea2fa1c8`,
is linked **statically** into QEMU. The private pkg-config file replaces
`-lslirp` with the absolute archive path and relocates its prefix, retaining
its existing GLib dependency flags. The shared library package is retained as
package provenance, not as a runtime dependency. Its `libslirp.so.0.4.0` hash is
`8323b74b15d0636350d559cdbf38ad9b8460f20580c1a45e9cad02ffe1164e0e`.

The retained link command and defined `slirp_new`, `slirp_input` and
`slirp_pollfds_poll` symbols support static libslirp linkage. The retained
symbol listing does not include `slirp_version_string`. ELF dependencies have
no `libslirp.so` NEEDED entry, but the executable **does contain a private
RUNPATH**: `/home/crab/qemu-tsc-deadline-slirp/sysroot/usr/lib/aarch64-linux-gnu`.
See the [ELF/link evidence](../toolchains/qemu/slirp/evidence/artifact-verification.txt).
Copying the binary to the parent's run directory preserves both the embedded
libslirp implementation and that absolute search path. The retained `ldd`
output resolves the other dynamic libraries from system paths, with versions
recorded in [provenance](../toolchains/qemu/slirp/evidence/provenance.txt).
Qualification therefore depends on the trusted Spark2 host-library environment;
this is not a hermetic executable or a portability claim for arbitrary hosts.
This documentation correction follows the
[source review](../audits/2026-10-26-qemu-slirp.md) and changes no binary or proof.

## Focused verification and boundary

The old executable reproduces the missing-user-backend error. The new one
starts with `pc-q35-8.2`, TCG, one CPU, 512 MiB, `-S`, no guest image, and exactly:

```text
-cpu Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,rdrand=on,enforce
-netdev user,id=net0
-device virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=
```

QMP reports `prelaunch`/`running=false`; `info network` reports real `type=user`
for `net0`; `info usernet` returns its libslirp connection table; PCI enumeration
shows `1af4:1041`. QMP `quit` returns success and the process exits zero. Startup,
QMP reads and shutdown have finite timeouts, with forced cleanup on failure.
See the [full transcript](../toolchains/qemu/slirp/evidence/smoke.log).

No guest is resumed, and no Linux or AluminOS tests are rerun: CPU semantics
are unchanged. This proves backend availability and exact CPU/device startup,
not packet exchange, TLS, OVMF handoff or AluminOS networking. Those remain the
parent's acceptance work. The original failure evidence remains untouched.
