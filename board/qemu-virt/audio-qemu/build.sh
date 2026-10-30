#!/usr/bin/env bash
set -euo pipefail
# Private dependency build only; never touch the supplied source or distro QEMU.
root=$(realpath -m "${1:?new ignored output directory}")
source_root=$(realpath "${2:?existing QEMU 8.2.2 source}")
network=${3:-disabled}
[[ $network == disabled || $network == enabled ]] || exit 2
slirp=--disable-slirp
[[ $network != enabled ]] || slirp=--enable-slirp
recipe=$(cd -- "$(dirname -- "$0")" && pwd)
[[ $root == */target/* && ! -e $root ]] || exit 2
expected=2719223e949cd52e00eaf35899b179570aa17624396700657b05dd57a933d75c
[[ $(sha256sum "$source_root/hw/audio/virtio-snd.c" | cut -d' ' -f1) == "$expected" ]] || exit 3
mkdir -p "$root"/{src,build,proof}
rsync -a --exclude=.git "$source_root/" "$root/src/"
python3 - "$root/src" "$root/proof/source-before.json" <<'PY'
import hashlib,json,sys
from pathlib import Path
root=Path(sys.argv[1])
Path(sys.argv[2]).write_text(json.dumps({p.relative_to(root).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(root.rglob('*')) if p.is_file()},sort_keys=True)+'\n')
PY
(cd "$root/src" && patch --batch --fuzz=0 -p1 < "$recipe/0001-pcm-info-used-length.patch")
# Reuse the existing read-only meson/ninja executables; writes stay in root.
export PATH=/home/crab/qemu-arm-net/venv/bin:$PATH
export PKG_CONFIG_PATH=/home/crab/qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu/pkgconfig
unset MAKEFLAGS NINJAFLAGS
(cd "$root/build" && "$root/src/configure" --target-list=aarch64-softmmu --disable-werror --disable-docs --disable-gtk --disable-sdl --enable-vnc --disable-opengl --enable-pixman --disable-tools --disable-guest-agent "$slirp" --enable-kvm --disable-tcg --disable-install-blobs --audio-drv-list= --firmwarepath=/usr/share/qemu:/usr/share/seabios:/usr/lib/ipxe/qemu > ../proof/configure.log 2>&1 && ninja -j2 qemu-system-aarch64 > ../proof/build.log 2>&1)
sha256sum "$root/build/qemu-system-aarch64" > "$root/proof/binary.sha256"
ldd "$root/build/qemu-system-aarch64" > "$root/proof/ldd.txt"
cp "$root/build/"{config.status,config-host.mak,config-host.h} "$root/proof/"
