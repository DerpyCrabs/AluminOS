#!/bin/sh
set -eu
root=/home/aluminos/linux-comparison/runtime
sh "$root/start-desktop.sh"
export DISPLAY=:0 XAUTHORITY="$root/Xauthority"
ready=0
for attempt in $(seq 1 20); do
 if xdpyinfo >/dev/null 2>&1; then ready=1; break; fi
 sleep 0.5
done
[ "$ready" -eq 1 ]
xrandr --output Virtual-1 --mode 1024x768 --rate 60
sudo systemd-run --unit=aluminos-comparison-wm --uid=aluminos \
 --setenv=DISPLAY=:0 --setenv=XAUTHORITY="$XAUTHORITY" /usr/bin/openbox --sm-disable
xrandr --query > "$root/display-runtime.txt"
