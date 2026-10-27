# ARM QEMU modern RX header derivative

Ready on Spark3:
`/home/crab/qemu-arm-net/build/qemu-system-aarch64`

SHA256: `0b9c361c274b92b8ae3f4183900e7c9cc3a73150415be057bfad57abd1f7e446`.

Built serial build invocation with at most eight Ninja jobs on Spark1, target
`aarch64-softmmu`, KVM enabled, TCG disabled, user-network/libslirp enabled. No
firmware target, distro-wide build, guest workaround or x86 deadline patch.
The binary and private runtime dependency were copied unchanged to Spark3;
`artifact.json` pins the actual binary, resolved dynamic dependencies and RAMFB.
The real ARM network guest is parent qualification. No x86 q35 qtest is claimed.

## Source and semantic fix

Source is the exact authenticated Ubuntu `qemu 1:8.2.2+ds-0ubuntu1.18` tree from
Spark3 `~/Projects/AluminOS-runs/aavmf-qemu-source/qemu-8.2.2+ds`.
The original remains untouched. Its full content inventory matches the new
Spark1 copy byte-for-byte (`evidence/source-verification.json`). Before
configuration the only changed file is `hw/net/virtio-net.c`, applying the same
fuzz-zero semantic patch as sibling `net-header/0004-modern-rx-num-buffers.patch`.
It writes num_buffers for VERSION_1 even without mergeable RX buffers. The
Ubuntu patch context differs by one line; no semantic adaptation was needed.
Source authentication and archive pins remain in
`toolchains/firmware/arm/qemu-evidence/`.

Spark1 retains full source/build/output/dependency trees at `~/qemu-arm-net`.
Full configure/build logs, source manifests, configuration, tool provenance and
binary identities are retained under `evidence/build/`. `build.sh` reproduces
into a freshly copied isolated root, not over existing outputs. Private build
headers/wheels came from the existing pinned Spark2 QEMU dependency workspace.

The first build inherited a static-slirp pkg-config override from that x86
workspace. It is retained as `output/qemu-system-aarch64-static-prior` on Spark1,
not installed on Spark3. The final build changes the isolated slirp.pc to
`Libs: -lslirp`, clears Meson dependency cache and reconfigures. Its authoritative
logs are `build-dynamic.log`, `reconfigure-dynamic.log`, `final-provenance.txt`,
`ldd-dynamic.txt`, `binary.sha256` and Spark3 `evidence/runtime/`. Earlier
`provenance.txt` describes the superseded static candidate and stops at the
first option-inspection command that needed an explicit ARM machine. The recipe
now supplies `-machine virt` for those option inspections.

## Runtime library and ROM behavior

The final binary has NEEDED `libslirp.so.0` and RUNPATH
`/home/crab/qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu`. The frozen copied
private library resolves there on Spark3, to `libslirp.so.0.4.0`, SHA256
`8323b74b15d0636350d559cdbf38ad9b8460f20580c1a45e9cad02ffe1164e0e`.
It is the existing pinned Ubuntu `4.7.0-1ubuntu3.1` artifact, matching installed
Spark3 package version; no library download/update was needed. All other actual
Spark3 runtime dependencies are independently hashed in `runtime-files.json`.
As with ordinary dynamic loading, LD_LIBRARY_PATH/preload overrides must be
excluded or separately authenticated by the launcher.

Configured firmware search is `/usr/share/qemu`, `/usr/share/seabios`,
`/usr/lib/ipxe/qemu`, confirmed by actual `-machine virt -L help`. No empty `-L`
removes these defaults. RAMFB retains its real `vgabios-ramfb.bin` lookup and
fw_cfg publication. The existing pinned installed `/usr/share/seabios` blob is
SHA256 `547afbe25102dd113e6c6c20a84d135e252ad2ba0d35521c097abbe16b85c29a`.
Parent must still rule out earlier same-name files and pin/suppress NIC ROMs for
its exact launch. `--disable-install-blobs` avoids building/installing bundled
firmware; it does not eliminate runtime ROM inputs. No ARM guest execution or
network acceptance is inferred from option inspection.
