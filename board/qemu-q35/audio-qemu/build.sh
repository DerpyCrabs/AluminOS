#!/usr/bin/env bash
set -euo pipefail
# Dedicated ARM-host x86/TCG qualification artifact; no system install or KVM claim.
root=$(realpath -m "${1:?new ignored output directory}")
source_root=$(realpath "${2:?read-only copied pinned network QEMU source}")
manifest=$(realpath "${3:?recorded network source inventory}")
recipe=$(cd -- "$(dirname -- "$0")" && pwd)
repo=$(realpath "$recipe/../../..")
[[ $root == */target/* && ! -e $root ]] || exit 2
[[ $(sha256sum "$manifest" | cut -d' ' -f1) == 7300e2e26e07d1020d7923788b8b9eb35a73d9636f56e5fec6806528392e16af ]] || exit 3
[[ $(sha256sum "$source_root/hw/audio/virtio-snd.c" | cut -d' ' -f1) == 99a13ef25d0729dd46e9947dea12986598b5b9242422a052fb05214f22e7794d ]] || exit 3
mkdir -p "$root"/{src,build,proof}
rsync -a --exclude=.git "$source_root/" "$root/src/"
python3 "$repo/toolchains/qemu/net-header/inventory.py" "$root/src" "$root/proof/source-before.json"
python3 - "$manifest" "$root/proof/source-before.json" <<'PY'
import json,sys
from pathlib import Path
a,b=[json.loads(Path(p).read_text()) for p in sys.argv[1:]]
# VCS metadata and path-bound Python bytecode are not compiled QEMU inputs.
def source(d):return {k:v for k,v in d.items() if not {'.git','__pycache__'}.intersection(Path(k).parts) and not k.endswith('.pyc')}
assert source(a)==source(b),'copied QEMU source differs from authenticated network closure'
PY
(cd "$root/src" && patch --batch --fuzz=0 -p1 < "$recipe/0001-pcm-info-used-length.patch")
python3 "$repo/toolchains/qemu/net-header/inventory.py" "$root/src" "$root/proof/source-after.json"
python3 - "$root/proof/source-before.json" "$root/proof/source-after.json" <<'PY'
import json,sys
from pathlib import Path
a,b=[json.loads(Path(p).read_text()) for p in sys.argv[1:]]
assert sorted(k for k in a.keys()|b.keys() if a.get(k)!=b.get(k))==['hw/audio/virtio-snd.c']
PY
export PATH="${QEMU_AUDIO_X86_TOOLS:?explicit existing Meson/Ninja bin directory}:$PATH"
export PKG_CONFIG_PATH="${QEMU_AUDIO_X86_PKG_CONFIG:?explicit private pkg-config directory}"
unset MAKEFLAGS NINJAFLAGS
(cd "$root/build" && "$root/src/configure" --target-list=x86_64-softmmu --disable-werror --disable-docs --disable-gtk --disable-sdl --enable-vnc --disable-opengl --enable-pixman --disable-tools --disable-guest-agent --enable-slirp --enable-tcg --disable-kvm --audio-drv-list= > ../proof/configure.log 2>&1 && ninja -j2 qemu-system-x86_64 > ../proof/build.log 2>&1)
sha256sum "$root/build/qemu-system-x86_64" > "$root/proof/binary.sha256"
ldd "$root/build/qemu-system-x86_64" > "$root/proof/ldd.txt"
cp "$root/build/"{config.status,config-host.mak,config-host.h} "$root/proof/"
