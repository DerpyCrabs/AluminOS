#!/usr/bin/env bash
set -euo pipefail

# Install nova_core.ko + nova_drm.ko, udev rules, modprobe config, and Mesa Zink profile for daily-driver Linux.
# Usage: install-module.sh [--build-dir DIR] [--prefix ROOT] [--dkms] [--dry-run]

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
BUILD_DIR="${NOVA_BUILD_DIR:-$HOME/Projects/a2000-linux/build}"
PREFIX=""
DKMS_INSTALL=0
DRY_RUN=0

while (($#)); do
    case "$1" in
        --build-dir) BUILD_DIR=$2; shift 2 ;;
        --prefix) PREFIX=$2; shift 2 ;;
        --dkms) DKMS_INSTALL=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help)
            sed -n '3,6p' "$0"
            exit 0
            ;;
        *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
done

run() {
    if ((DRY_RUN)); then
        printf '[dry-run] %s\n' "$*"
    else
        "$@"
    fi
}

if [[ ! -f "$BUILD_DIR/include/config/kernel.release" ]]; then
    echo "Missing kernel build metadata in $BUILD_DIR (run scripts/a2000-linux/kernel.sh first)" >&2
    exit 1
fi

KREL=$(<"$BUILD_DIR/include/config/kernel.release")
NOVA_CORE="$BUILD_DIR/drivers/gpu/nova-core/nova_core.ko"
NOVA_DRM="$BUILD_DIR/drivers/gpu/drm/nova/nova_drm.ko"

for ko in "$NOVA_CORE" "$NOVA_DRM"; do
    [[ -f "$ko" ]] || { echo "Missing built module: $ko" >&2; exit 1; }
done

MOD_DEST="$PREFIX/usr/lib/modules/$KREL/updates/nova"
UDEV_DEST="$PREFIX/etc/udev/rules.d"
PROF_DEST="$PREFIX/etc/profile.d"
MODPROBE_DEST="$PREFIX/etc/modprobe.d"

run install -d -m 0755 "$MOD_DEST" "$UDEV_DEST" "$PROF_DEST" "$MODPROBE_DEST"
run install -m 0644 "$NOVA_CORE" "$MOD_DEST/nova_core.ko"
run install -m 0644 "$NOVA_DRM" "$MOD_DEST/nova_drm.ko"
run install -m 0644 "$SCRIPT_DIR/99-nova-gpu.rules" "$UDEV_DEST/99-nova-gpu.rules"
run install -m 0644 "$SCRIPT_DIR/nova-zink.sh" "$PROF_DEST/nova-zink.sh"
run install -m 0644 "$SCRIPT_DIR/nova-modprobe.conf" "$MODPROBE_DEST/nova-gpu.conf"

if ((DKMS_INSTALL)); then
    DKMS_SRC="$PREFIX/usr/src/nova-gpu-0.1.0"
    run install -d -m 0755 "$DKMS_SRC"
    run install -m 0644 "$SCRIPT_DIR/dkms.conf" "$DKMS_SRC/dkms.conf"
    run install -m 0644 "$SCRIPT_DIR/Makefile" "$DKMS_SRC/Makefile"
fi

if [[ -z "$PREFIX" ]]; then
    run depmod -a "$KREL"
    if command -v udevadm >/dev/null 2>&1; then
        run udevadm control --reload-rules || true
    fi
fi

echo "Nova daily-driver package installed for kernel $KREL (prefix=${PREFIX:-/})."
