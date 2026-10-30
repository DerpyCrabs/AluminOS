#!/usr/bin/env bash
# Separate Goal1c candidate. Existing approved QEMU installation stays immutable.
set -euo pipefail
[[ $(hostname -s) == spark-a862 ]] || exit 2
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
INVENTORY=${QEMU_SOURCE_INVENTORY:-$HERE/../../../toolchains/qemu/net-header/inventory.py}
OLD=/home/crab/qemu-tsc-deadline-net-header
ROOT=/home/crab/qemu-tsc-deadline-smp
[[ ! -e "$ROOT" ]] || { echo 'Requires new root'; exit 2; }
echo "6ad09891e964cef55a10db8b86f238d6f3162bb84010bcf9f752b75d20985147  $OLD/build/qemu-system-x86_64" | sha256sum -c -
mkdir -p "$ROOT"/{src,build,proof}
exec > >(tee "$ROOT/proof/build-driver.log") 2>&1
python3 "$INVENTORY" "$OLD/src/qemu-8.2.2" "$ROOT/proof/old-source-before.json"
cp -a "$OLD/downloads" "$OLD/sysroot" "$ROOT/"
cp -a "$OLD/src/qemu-8.2.2" "$ROOT/src/"
cp "$HERE/0005-explicit-four-cpu-deadline.patch" "$ROOT/downloads/"
for pc in "$ROOT"/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/*.pc; do
    sed -i "s|$OLD|$ROOT|g" "$pc"
done
python3 -m venv "$ROOT/venv"
"$ROOT/venv/bin/pip" install --no-index --find-links "$ROOT/downloads" meson==1.2.3 ninja==1.13.2
export PATH="$ROOT/venv/bin:$PATH" PKG_CONFIG_PATH="$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig" LC_ALL=C.UTF-8 TZ=UTC
unset MAKEFLAGS NINJAFLAGS
(cd "$ROOT/src/qemu-8.2.2" && patch --batch --fuzz=0 -p1 < "$ROOT/downloads/0005-explicit-four-cpu-deadline.patch")
python3 "$INVENTORY" "$ROOT/src/qemu-8.2.2" "$ROOT/proof/new-source-before.json"
cfg=(--target-list=x86_64-softmmu --disable-werror --disable-docs --disable-gtk --disable-sdl --enable-vnc --disable-opengl --enable-pixman --disable-tools --disable-guest-agent --enable-slirp)
printf '%q ' "${cfg[@]}" > "$ROOT/proof/configure-args.txt"
(cd "$ROOT/build" && ../src/qemu-8.2.2/configure "${cfg[@]}" > ../proof/configure.log 2>&1 && ninja -j8 qemu-system-x86_64 > ../proof/build.log 2>&1)
chmod a-w "$ROOT/build/qemu-system-x86_64"
python3 "$INVENTORY" "$OLD/src/qemu-8.2.2" "$ROOT/proof/old-source-after.json"
cmp "$ROOT/proof/old-source-before.json" "$ROOT/proof/old-source-after.json"
python3 "$INVENTORY" "$ROOT/src/qemu-8.2.2" "$ROOT/proof/new-source-after.json"
{
    date -u +%FT%TZ; hostname; cc --version; ld --version; ninja --version; meson --version
    cat "$ROOT/proof/configure-args.txt"; echo
    sha256sum "$ROOT/downloads/0005-explicit-four-cpu-deadline.patch" "$OLD/build/qemu-system-x86_64" "$ROOT/build/qemu-system-x86_64"
    ldd "$ROOT/build/qemu-system-x86_64"
} > "$ROOT/proof/provenance.txt"
echo 'Candidate built; launch-policy and guest qualification still required.'
