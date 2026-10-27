#!/usr/bin/env bash
# Run on Spark2 only; never execute guests or overwrite either previous QEMU.
set -euo pipefail
[[ $(hostname -s) == spark-a862 ]] || { echo 'Spark2 only' >&2; exit 2; }
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
OLD=/home/crab/qemu-tsc-deadline-invtsc
ROOT=${QEMU_SLIRP_ROOT:-/home/crab/qemu-tsc-deadline-slirp}
[[ ! -e "$ROOT" ]] || { echo 'Requires a new root' >&2; exit 2; }
mkdir -p "$ROOT"/{downloads,src,build,output,proof,sysroot}
exec > >(tee "$ROOT/proof/build-driver.log") 2>&1
printf '%s\n' "$ROOT" > "$ROOT/proof/root.txt"
echo 'f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d  /home/crab/qemu-tsc-deadline-invtsc/build/qemu-system-x86_64' | sha256sum -c -
cp "$OLD"/downloads/{qemu-8.2.2.tar.xz,glib-dev.deb,pcre-dev.deb,pixman-dev.deb,*.whl} "$ROOT/downloads/"
cp "$OLD"/000*.patch "$ROOT/downloads/"
(cd "$ROOT/downloads" && sha256sum -c "$HERE/inputs.sha256")
(cd "$ROOT/downloads" && apt-get download libslirp-dev=4.7.0-1ubuntu3.1 libslirp0=4.7.0-1ubuntu3.1)
(cd "$ROOT/downloads" && sha256sum -c "$HERE/slirp.sha256")
for p in "$ROOT"/downloads/*.deb; do dpkg-deb -x "$p" "$ROOT/sysroot"; done
for pc in "$ROOT"/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/*.pc; do
 sed -i "s|^prefix=/usr|prefix=$ROOT/sysroot/usr|" "$pc"
done
for lib in glib-2.0 gthread-2.0 pixman-1; do
 ln -sf "/usr/lib/aarch64-linux-gnu/lib$lib.so.0" "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/lib$lib.so"
done
# Bind only libslirp statically; retain the previous QEMU's dynamic host libraries.
cp "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/slirp.pc" "$ROOT/proof/slirp.pc.before"
sed -i "s|-lslirp|$ROOT/sysroot/usr/lib/aarch64-linux-gnu/libslirp.a|" "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/slirp.pc"
cp "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/slirp.pc" "$ROOT/proof/slirp.pc"
python3 -m venv "$ROOT/venv"
"$ROOT/venv/bin/pip" install --no-index --find-links "$ROOT/downloads" meson==1.2.3 ninja==1.13.2
export PATH="$ROOT/venv/bin:$PATH"
export PKG_CONFIG_PATH="$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig"
unset MAKEFLAGS NINJAFLAGS
export LC_ALL=C.UTF-8 TZ=UTC
cp "$OLD/build/config.status" "$ROOT/proof/old-config.status"
cp "$OLD/build/config-host.mak" "$ROOT/proof/old-config-host.mak"
cp "$OLD/build/config-host.h" "$ROOT/proof/old-config-host.h"
cp "$OLD/proof/provenance.txt" "$ROOT/proof/old-provenance.txt"
python3 "$HERE/inventory.py" "$OLD/src/qemu-8.2.2" "$ROOT/proof/old-source.json"
python3 "$HERE/inventory.py" /home/crab/Projects/AluminOS-runs/run.tY9hcEfe "$ROOT/proof/failure-run-before.json"
tar -xJf "$ROOT/downloads/qemu-8.2.2.tar.xz" -C "$ROOT/src"
for p in "$ROOT"/downloads/000*.patch; do (cd "$ROOT/src/qemu-8.2.2" && patch --batch --fuzz=0 -p1 < "$p"); done
# Preserve the exact already-resolved dtc subproject, including its revision.
cp -a "$OLD/src/qemu-8.2.2/subprojects/dtc" "$ROOT/src/qemu-8.2.2/subprojects/dtc"
python3 "$HERE/inventory.py" "$ROOT/src/qemu-8.2.2" "$ROOT/proof/new-source-before.json"
python3 "$HERE/compare-source.py" "$ROOT/proof/old-source.json" "$ROOT/proof/new-source-before.json" | tee "$ROOT/proof/source-comparison.txt"
cfg=(--target-list=x86_64-softmmu --disable-werror --disable-docs --disable-gtk --disable-sdl --enable-vnc --disable-opengl --enable-pixman --disable-tools --disable-guest-agent --enable-slirp)
printf '%q ' "${cfg[@]}" > "$ROOT/proof/configure-args.txt"
(cd "$ROOT/build" && ../src/qemu-8.2.2/configure "${cfg[@]}" > ../proof/configure.log 2>&1 && ninja -j8 qemu-system-x86_64 > ../proof/build.log 2>&1)
cp "$ROOT/build/"{config.status,config-host.mak,config-host.h} "$ROOT/proof/"
cp "$ROOT/build/qemu-system-x86_64" "$ROOT/output/qemu-system-x86_64"
chmod a-w "$ROOT/build/qemu-system-x86_64" "$ROOT/output/qemu-system-x86_64"
python3 "$HERE/inventory.py" "$ROOT/src/qemu-8.2.2" "$ROOT/proof/new-source-after.json"
python3 "$HERE/compare-source.py" "$ROOT/proof/old-source.json" "$ROOT/proof/new-source-after.json" >> "$ROOT/proof/source-comparison.txt"
python3 "$HERE/inventory.py" "$OLD/src/qemu-8.2.2" "$ROOT/proof/old-source-after.json"
cmp "$ROOT/proof/old-source.json" "$ROOT/proof/old-source-after.json"
python3 "$HERE/inventory.py" /home/crab/Projects/AluminOS-runs/run.tY9hcEfe "$ROOT/proof/failure-run-after.json"
cmp "$ROOT/proof/failure-run-before.json" "$ROOT/proof/failure-run-after.json"
python3 "$HERE/smoke.py" "$ROOT" | tee "$ROOT/proof/smoke.log"
{
 date -u +%FT%TZ; hostname; uname -a; cc --version; ld --version; ninja --version; meson --version
 echo 'upstream v8.2.2 11aa0b1ff115b86160c4d37e7c37e6a6b13b77ea'
 echo 'build: ninja -j8 qemu-system-x86_64; libslirp static from Ubuntu arm64 4.7.0-1ubuntu3.1'
 cat "$ROOT/proof/configure-args.txt"; echo
 (cd "$ROOT/downloads" && sha256sum *)
 sha256sum "$OLD/build/qemu-system-x86_64" "$ROOT/build/qemu-system-x86_64" "$ROOT/output/qemu-system-x86_64" "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/libslirp.a"
 ldd "$ROOT/build/qemu-system-x86_64"
 dpkg-query -W libglib2.0-0t64 libpcre2-8-0 libpixman-1-0 zlib1g libzstd1 libncursesw6 libtinfo6 libc6
 dpkg-deb -f "$ROOT/downloads/libslirp-dev_4.7.0-1ubuntu3.1_arm64.deb"
} > "$ROOT/proof/provenance.txt"
bash "$HERE/verify-artifacts.sh"
echo "Frozen candidate: $ROOT/build/qemu-system-x86_64"
