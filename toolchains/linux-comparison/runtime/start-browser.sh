#!/bin/sh
# Run only after the genuine Linux build and the selected 8GiB benchmark reboot.
set -eu
root=/home/aluminos/linux-comparison
cpus=${1:-1}
case "$cpus" in 1|4) ;; *) exit 2 ;; esac
[ "$(nproc)" -eq "$cpus" ]
[ "$(awk '/MemTotal/ {print $2}' /proc/meminfo)" -gt 7000000 ]
[ "$(awk '/MemTotal/ {print $2}' /proc/meminfo)" -lt 8500000 ]
[ -x "$root/build/bin/WebDriver" ]
mkdir -p "$root/runtime/browser-config" /home/aluminos/.al-run
chmod 700 /home/aluminos/.al-run
sudo systemd-run --unit=aluminos-comparison-browser --uid=aluminos \
 --working-directory="$root/build/bin" \
 --setenv=DISPLAY=:0 --setenv=XAUTHORITY="$root/runtime/Xauthority" \
 --setenv=FONTCONFIG_FILE=/res/fonts.conf --setenv=QT_QPA_PLATFORM=xcb \
 --setenv=QT_SCALE_FACTOR=1 --setenv=QT_AUTO_SCREEN_SCALE_FACTOR=0 \
 --setenv=XDG_CONFIG_HOME="$root/runtime/browser-config" \
 --setenv=XDG_RUNTIME_DIR=/home/aluminos/.al-run \
 "$root/build/bin/WebDriver" --listen-address 127.0.0.1 \
 --force-cpu-painting --certificate "$root/runtime/ca.pem"
