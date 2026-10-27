#!/usr/bin/env bash
set -euo pipefail
[[ $(hostname -s) == spark-a862 ]] || exit 2
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
OLD=/home/crab/qemu-tsc-deadline-slirp
ROOT=/home/crab/qemu-tsc-deadline-net-header
[[ ! -e "$ROOT" ]] || { echo 'Requires new root'; exit 2; }
mkdir -p "$ROOT"/{src,build,output,proof}
exec > >(tee "$ROOT/proof/build-driver.log") 2>&1
echo 'a958341cffa899c9303db4891598f8e84c823544e6131e2a4cb46a8178517072  /home/crab/qemu-tsc-deadline-slirp/build/qemu-system-x86_64' | sha256sum -c -
python3 "$HERE/inventory.py" "$OLD/src/qemu-8.2.2" "$ROOT/proof/old-source-before.json"
cp -a "$OLD/downloads" "$OLD/sysroot" "$ROOT/"
cp -a "$OLD/src/qemu-8.2.2" "$ROOT/src/"
cp "$HERE/0004-modern-rx-num-buffers.patch" "$ROOT/downloads/"
for pc in "$ROOT"/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/*.pc; do
 sed -i "s|$OLD|$ROOT|g" "$pc"
done
python3 -m venv "$ROOT/venv"
"$ROOT/venv/bin/pip" install --no-index --find-links "$ROOT/downloads" meson==1.2.3 ninja==1.13.2
export PATH="$ROOT/venv/bin:$PATH" PKG_CONFIG_PATH="$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig" LC_ALL=C.UTF-8 TZ=UTC
unset MAKEFLAGS NINJAFLAGS
(cd "$ROOT/src/qemu-8.2.2" && patch --batch --fuzz=0 -p1 < "$ROOT/downloads/0004-modern-rx-num-buffers.patch")
python3 "$HERE/inventory.py" "$ROOT/src/qemu-8.2.2" "$ROOT/proof/new-source-before.json"
cfg=(--target-list=x86_64-softmmu --disable-werror --disable-docs --disable-gtk --disable-sdl --enable-vnc --disable-opengl --enable-pixman --disable-tools --disable-guest-agent --enable-slirp)
printf '%q ' "${cfg[@]}" > "$ROOT/proof/configure-args.txt"
(cd "$ROOT/build" && ../src/qemu-8.2.2/configure "${cfg[@]}" > ../proof/configure.log 2>&1 && ninja -j8 qemu-system-x86_64 > ../proof/build.log 2>&1)
cp "$ROOT/build/"{config.status,config-host.mak,config-host.h} "$ROOT/proof/"
cp "$ROOT/build/qemu-system-x86_64" "$ROOT/output/qemu-system-x86_64"
chmod a-w "$ROOT/build/qemu-system-x86_64" "$ROOT/output/qemu-system-x86_64"
python3 "$HERE/inventory.py" "$OLD/src/qemu-8.2.2" "$ROOT/proof/old-source-after.json"
cmp "$ROOT/proof/old-source-before.json" "$ROOT/proof/old-source-after.json"
python3 "$HERE/inventory.py" "$ROOT/src/qemu-8.2.2" "$ROOT/proof/new-source-after.json"
{
 date -u +%FT%TZ; hostname; uname -a; cc --version; ld --version; ninja --version; meson --version
 cat "$ROOT/proof/configure-args.txt"; echo
 (cd "$ROOT/downloads" && sha256sum *)
 sha256sum "$OLD/build/qemu-system-x86_64" "$ROOT/build/qemu-system-x86_64" "$ROOT/output/qemu-system-x86_64" "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/libslirp.a"
 readelf -d "$ROOT/build/qemu-system-x86_64"; ldd "$ROOT/build/qemu-system-x86_64"
 nm "$ROOT/build/qemu-system-x86_64" | grep -E ' [Tt] slirp_(new|input|pollfds_poll)$'
 dpkg-query -W libglib2.0-0t64 libpcre2-8-0 libpixman-1-0 zlib1g libzstd1 libncursesw6 libtinfo6 libc6
} > "$ROOT/proof/provenance.txt"
echo 'Candidate frozen; focused qtest qualification still required.'
