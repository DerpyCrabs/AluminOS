#!/usr/bin/env bash
set -euo pipefail
[[ $(hostname -s) == spark-a862 ]] || exit 2
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
ROOT=${QEMU_SLIRP_ROOT:-/home/crab/qemu-tsc-deadline-slirp}
OLD=/home/crab/qemu-tsc-deadline-invtsc
python3 "$HERE/rom-snapshot.py" "$ROOT/src/qemu-8.2.2/pc-bios" "$ROOT/output/pc-bios" "$ROOT/proof/qemu-roms.json"
echo "ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4  $ROOT/proof/qemu-roms.json" | sha256sum -c - | tee "$ROOT/proof/rom-verification.txt"
{
    sha256sum "$ROOT/proof/"{qemu-roms.json,old-source.json,new-source-before.json,new-source-after.json,failure-run-before.json,failure-run-after.json}
    sha256sum "$ROOT/build/qemu-system-x86_64" "$OLD/build/qemu-system-x86_64"
    sha256sum "$ROOT/sysroot/usr/lib/aarch64-linux-gnu/"libslirp.{a,so.0.4.0}
    git -C "$ROOT/src/qemu-8.2.2/subprojects/dtc" rev-parse HEAD
    git -C "$ROOT/src/qemu-8.2.2/subprojects/dtc" status --porcelain
    diff -u "$ROOT/proof/old-config-host.h" "$ROOT/proof/config-host.h" || [[ $? == 1 ]]
    readelf -d "$ROOT/build/qemu-system-x86_64" | grep -E 'NEEDED|RPATH|RUNPATH'
    nm "$ROOT/build/qemu-system-x86_64" | grep -E ' [Tt] slirp_(new|input|pollfds_poll|version_string)$'
    grep -F 'libslirp.a' "$ROOT/build/build.ninja"
} > "$ROOT/proof/artifact-verification.txt"
# Ensure a run-local executable copy needs no private libslirp path (parent layout).
ldd "$ROOT/output/qemu-system-x86_64" > "$ROOT/proof/output-ldd.txt"
! grep -E 'libslirp|not found' "$ROOT/proof/output-ldd.txt"
echo 'f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d  /home/crab/qemu-tsc-deadline-invtsc/build/qemu-system-x86_64' | sha256sum -c -
