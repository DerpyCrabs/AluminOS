#!/bin/sh
# Run in the Linux guest; X11 is local-only and cookie authenticated.
set -eu
root=/home/aluminos/linux-comparison/runtime
sudo mkdir -p /etc/X11/xorg.conf.d
sudo install -m 0644 "$root/xorg.conf" /etc/X11/xorg.conf.d/20-comparison.conf
export DISPLAY=:0 XAUTHORITY="$root/Xauthority"
if [ ! -f "$XAUTHORITY" ]; then
 touch "$XAUTHORITY"
 chmod 600 "$XAUTHORITY"
 cookie=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
 xauth -f "$XAUTHORITY" add :0 . "$cookie"
fi
sudo systemd-run --unit=aluminos-comparison-xorg --property=Restart=no \
 /usr/bin/Xorg :0 -auth "$XAUTHORITY" -nolisten tcp -noreset vt7 -logfile "$root/Xorg.log"
# This script starts the server only. Inspect Xorg readiness before launching WM/browser.
