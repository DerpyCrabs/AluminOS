#!/usr/bin/env bash
set -euo pipefail
recipe=$(cd "$(dirname "$0")" && pwd)
work=$PWD/target/intel-qemu
mkdir -p "$work/build"
if [[ ! -d "$work/src/.git" ]]; then
    git clone --depth 1 --branch v11.1.3 https://github.com/qemu/qemu.git "$work/src"
fi
cd "$work/src"
[[ $(git rev-parse HEAD) == 005c61c0ef6f6ae615283440b4bb7be51b2c6ddd ]]
patch_file=$recipe/11.1-modern-rx-count.patch
if ! git apply --reverse --check "$patch_file" 2>/dev/null; then
    git apply "$patch_file"
fi
cd "$work/build"
if [[ ! -f build.ninja ]]; then
    ../src/configure --target-list=x86_64-softmmu --enable-kvm --enable-slirp --disable-docs --disable-werror --disable-gtk --disable-sdl --disable-tcg
fi
ninja -j"${CARGO_BUILD_JOBS:-4}" qemu-system-x86_64
python3 "$recipe/rx-header-qtest.py" "$work" --roms "$work/src/pc-bios"
sha256sum qemu-system-x86_64
