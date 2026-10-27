#!/usr/bin/env bash
set -euo pipefail
[[ $(hostname -s) == spark-13c3 ]] || exit 2
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
ROOT=/home/crab/qemu-arm-net
SOURCE="$ROOT/src/qemu-8.2.2+ds"
[[ ! -e "$ROOT/build/build.ninja" ]] || exit 2
exec > >(tee "$ROOT/proof/build-driver.log") 2>&1
python3 "$HERE/inventory.py" "$SOURCE" "$ROOT/proof/source-before.json"
for pc in "$ROOT"/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/*.pc; do
 sed -i 's|/home/crab/qemu-tsc-deadline-net-header|/home/crab/qemu-arm-net|g' "$pc"
done
# The old x86 private pc file forced static linkage. ARM uses the pinned
# installed libslirp.so.0 and records actual runtime resolution on each host.
sed -i 's|^Libs:.*|Libs: -lslirp|' "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/slirp.pc"
python3 -m venv "$ROOT/venv"
"$ROOT/venv/bin/pip" install --no-index --find-links "$ROOT/downloads" meson==1.2.3 ninja==1.13.2
export PATH="$ROOT/venv/bin:$PATH" PKG_CONFIG_PATH="$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig" LC_ALL=C.UTF-8 TZ=UTC
unset MAKEFLAGS NINJAFLAGS
(cd "$SOURCE" && patch --batch --fuzz=0 -p1 < "$HERE/0004-modern-rx-num-buffers.patch")
python3 "$HERE/inventory.py" "$SOURCE" "$ROOT/proof/source-patched.json"
cfg=(--target-list=aarch64-softmmu --disable-werror --disable-docs --disable-gtk --disable-sdl --enable-vnc --disable-opengl --enable-pixman --disable-tools --disable-guest-agent --enable-slirp --enable-kvm --disable-tcg --disable-install-blobs --firmwarepath=/usr/share/qemu:/usr/share/seabios:/usr/lib/ipxe/qemu)
printf '%q ' "${cfg[@]}" > "$ROOT/proof/configure-args.txt"
(cd "$ROOT/build" && "$SOURCE/configure" "${cfg[@]}" > ../proof/configure.log 2>&1 && ninja -j8 qemu-system-aarch64 > ../proof/build.log 2>&1)
cp "$ROOT/build/"{config.status,config-host.mak,config-host.h} "$ROOT/proof/"
cp "$ROOT/build/qemu-system-aarch64" "$ROOT/output/qemu-system-aarch64"
chmod a-w "$ROOT/build/qemu-system-aarch64" "$ROOT/output/qemu-system-aarch64"
python3 "$HERE/inventory.py" "$SOURCE" "$ROOT/proof/source-after.json"
{
 date -u +%FT%TZ; hostname; uname -a; cc --version; ld --version; ninja --version; meson --version
 sha256sum "$ROOT/build/qemu-system-aarch64" "$ROOT/output/qemu-system-aarch64"
 readelf -d "$ROOT/build/qemu-system-aarch64"; ldd "$ROOT/build/qemu-system-aarch64"
 "$ROOT/build/qemu-system-aarch64" --version
 "$ROOT/build/qemu-system-aarch64" -accel help
 "$ROOT/build/qemu-system-aarch64" -machine virt -netdev help
 "$ROOT/build/qemu-system-aarch64" -machine virt -L help
 dpkg-query -W libglib2.0-0t64 libpcre2-8-0 libpixman-1-0 zlib1g libzstd1 libslirp0 libc6
} > "$ROOT/proof/provenance.txt"
