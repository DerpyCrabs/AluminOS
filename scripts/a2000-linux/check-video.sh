#!/bin/bash
set -eu
[[ $# == 1 && -c $1 ]] || { echo "usage: check-video.sh RENDER_NODE" >&2; exit 2; }
export VK_DRIVER_FILES=/a2000/nova.json NVK_EXPERIMENTAL=video
exec timeout -k 2 12 /a2000/check-video "$1"
