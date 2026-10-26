#!/usr/bin/env bash
# Private Spark-only build. Never installs QEMU or uses apt/sudo.
set -euo pipefail
case "$(hostname)" in spark-a862|spark-acb5) ;; *) echo 'Build/test execution requires Spark2 or Spark3' >&2; exit 2;; esac
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
ROOT=${QEMU_DEADLINE_ROOT:-$HOME/qemu-tsc-deadline-invtsc}
mkdir -p "$ROOT"/{downloads,src,src-unpatched,build,build-unpatched,proof,tests}
exec 9>"$ROOT/build.lock"
flock -n 9 || { echo 'Another private QEMU build is active' >&2; exit 2; }
(cd "$HERE" && sha256sum -c SHA256SUMS)
fetch() {
 local name=$1 url=$2 hash=$3
 if ! echo "$hash  $ROOT/downloads/$name" | sha256sum -c --status; then
  curl --fail --location --max-time 180 -o "$ROOT/downloads/$name.tmp" "$url"
  echo "$hash  $ROOT/downloads/$name.tmp" | sha256sum -c -
  mv "$ROOT/downloads/$name.tmp" "$ROOT/downloads/$name"
 fi
}
fetch qemu-8.2.2.tar.xz https://download.qemu.org/qemu-8.2.2.tar.xz 847346c1b82c1a54b2c38f6edbd85549edeb17430b7d4d3da12620e2962bc4f3
fetch glib-dev.deb https://ports.ubuntu.com/pool/main/g/glib2.0/libglib2.0-dev_2.80.0-6ubuntu3.9_arm64.deb b943e43170f01f21f264b52a6f9c240c24f0eb4ffdb7e939f7f126813bfeee34
fetch pcre-dev.deb https://ports.ubuntu.com/pool/main/p/pcre2/libpcre2-dev_10.42-4ubuntu2.1_arm64.deb 7a7701e6c1224666b7fbd4cacface20ad80dd9c3345ccdcf7ee56fb0babe9ffe
fetch pixman-dev.deb https://ports.ubuntu.com/pool/main/p/pixman/libpixman-1-dev_0.42.2-1build1_arm64.deb 019acc35083e9e3fde9fe69710bdebbec8927dc2c4870b812ec5194550da7634
for package in glib-dev pcre-dev pixman-dev; do dpkg-deb -x "$ROOT/downloads/$package.deb" "$ROOT/sysroot"; done
for pc in "$ROOT"/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig/*.pc; do
 sed -i "s|^prefix=/usr|prefix=$ROOT/sysroot/usr|" "$pc"
done
for lib in glib-2.0 gthread-2.0 pixman-1; do
 test -e "/usr/lib/aarch64-linux-gnu/lib$lib.so.0"
 ln -sf "/usr/lib/aarch64-linux-gnu/lib$lib.so.0" "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/lib$lib.so"
done
if ! test -x "$ROOT/venv/bin/python"; then python3 -m venv "$ROOT/venv"; fi
"$ROOT/venv/bin/pip" download --only-binary=:all: --no-deps --dest "$ROOT/downloads" ninja==1.13.2 meson==1.2.3
(cd "$ROOT/downloads" && sha256sum -c "$HERE/wheels.sha256")
"$ROOT/venv/bin/pip" install --no-index --find-links "$ROOT/downloads" ninja==1.13.2 meson==1.2.3
export PATH="$ROOT/venv/bin:$PATH"
export PKG_CONFIG_PATH="$ROOT/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig"
# Always reconstruct source from the verified archive in a staging directory.
# This prevents stale/hand-edited source from being certified by a patch receipt.
stage=$(mktemp -d "$ROOT/source-stage.XXXXXX")
trap 'rm -rf "$stage"' EXIT
tar -xJf "$ROOT/downloads/qemu-8.2.2.tar.xz" -C "$stage"
mkdir -p "$ROOT/src-unpatched/qemu-8.2.2"
rsync -a --checksum --delete "$stage/qemu-8.2.2/" "$ROOT/src-unpatched/qemu-8.2.2/"
while IFS= read -r patchname; do
 (cd "$stage/qemu-8.2.2" && patch --batch --fuzz=0 -p1 < "$HERE/$patchname")
done < "$HERE/series"
# rsync preserves mtimes for identical files, avoiding unnecessary recompilation.
rsync -a --checksum --delete "$stage/qemu-8.2.2/" "$ROOT/src/qemu-8.2.2/"
for f in guest.c start.S link.ld; do
 cmp "$HERE/tests/$f" "$ROOT/src/qemu-8.2.2/tests/tcg/i386/system/tsc-deadline/$f"
done
cfg=(--target-list=x86_64-softmmu --disable-werror --disable-docs --disable-gtk --disable-sdl --enable-vnc --disable-opengl --enable-pixman --disable-tools --disable-guest-agent)
(cd "$ROOT/build" && ../src/qemu-8.2.2/configure "${cfg[@]}" >../proof/configure.log 2>&1 && ninja -j8 qemu-system-x86_64 tests/qtest/tsc-deadline-test >../proof/build-patched.log 2>&1)
# Matching build configuration for the red baseline.
(cd "$ROOT/build-unpatched" && ../src-unpatched/qemu-8.2.2/configure "${cfg[@]}" >../proof/configure-unpatched.log 2>&1 && ninja -j8 qemu-system-x86_64 >../proof/build-unpatched.log 2>&1)
cp "$ROOT/build-unpatched/qemu-system-x86_64" "$ROOT/qemu-system-x86_64-unpatched"
FROZEN=${QEMU_FROZEN_BINARY:-/home/crab/qemu-tsc-deadline/build/qemu-system-x86_64}
echo "655a63746d92c64a1881969bdcc0ad87e59e8018af6310fda091664ab339389f  $FROZEN" | sha256sum -c -
cp "$FROZEN" "$ROOT/qemu-system-x86_64-frozen"
cp "$HERE"/tests/* "$ROOT/tests/"
(cd "$ROOT/tests" && bash build-guests.sh)
python3 "$ROOT/tests/run.py" | tee "$ROOT/proof/focused-results.log"
{
 date -u +%FT%TZ
 hostname
 uname -a
 cc --version
 clang --version
 ld.lld --version
 ninja --version
 meson --version
 printf 'configure'; printf ' %q' "${cfg[@]}"; printf '\n'
 printf 'base 11aa0b1ff115b86160c4d37e7c37e6a6b13b77ea\n'
 (cd "$HERE" && while read -r patchname; do sha256sum "$patchname"; done < series)
 sha256sum "$ROOT"/downloads/{qemu-8.2.2.tar.xz,*.deb,*.whl}
 sha256sum "$ROOT"/{build/qemu-system-x86_64,qemu-system-x86_64-unpatched,tests/*.elf,src/qemu-8.2.2/pc-bios/bios-256k.bin,src/qemu-8.2.2/pc-bios/vgabios-stdvga.bin}
 ldd "$ROOT/build/qemu-system-x86_64"
 dpkg-query -W libglib2.0-0t64 libpcre2-8-0 libpixman-1-0 zlib1g
} > "$ROOT/proof/provenance.txt"
printf 'Verified private binary: %s\n' "$ROOT/build/qemu-system-x86_64"
