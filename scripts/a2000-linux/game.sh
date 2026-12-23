#!/bin/bash
# Invoked by guest-init as the guest user after the Wayland compositor is ready.
set -euo pipefail

fail() { printf 'A2000: GAME ERROR %s\n' "$*" >&2; exit 1; }

check_guest() {
    local source point fs options rest game=no tmp=no
    [[ $EUID == 1000 && ${HOME:-} == /tmp/guest && ${XDG_RUNTIME_DIR:-} == /run/user/1000 &&
       ${WAYLAND_DISPLAY:-} == wayland-* && -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY ]] ||
        fail 'requires the A2000 guest Wayland session'
    grep -Eq '(^| )a2000.driver=(nova-kms|nouveau|nvidia)( |$)' /proc/cmdline || fail 'requires the GPU guest'
    while read -r source point fs options rest; do
        if [[ $point == /game && $fs == 9p && ,$options, == *,ro,* && ,$options, != *,noexec,* ]]; then
            game=yes
        fi
        if [[ $point == /tmp && $fs == tmpfs ]]; then tmp=yes; fi
    done </proc/self/mounts
    [[ $game == yes && $tmp == yes ]] || fail 'expected read-only executable /game over 9p and tmpfs /tmp'
    local file
    for file in bin/x64/Cyberpunk2077.exe archive/pc/content/basegame_1_engine.archive \
                archive/pc/content/basegame_2_mainmenu.archive r6/cache/final.redscripts r6/cache/tweakdb.bin; do
        [[ -s /game/$file && -r /game/$file ]] || fail "missing or unreadable /game/$file"
    done
    [[ -s /a2000/benchmark.json ]] || fail 'Benchmark ICD is absent'
}

cleanup() {
    local status=$?
    trap - EXIT INT TERM
    set +e
    if [[ -n ${pid:-} ]]; then kill -TERM "$pid" 2>/dev/null; fi
    timeout -k 1 4 wineserver -k
    timeout -k 1 5 wineserver -w || status=1
    if [[ -n ${pid:-} ]]; then
        kill -KILL "$pid" 2>/dev/null
        wait "$pid" 2>/dev/null
    fi
    printf 'A2000: GAME EXIT status=%d\n' "$status"
    exit "$status"
}

check_guest
dlss=no
case ${1:-benchmark} in
    benchmark) args=(-benchmark) ;;
    dlss) args=(-benchmark); dlss=yes ;;
    scanout) args=(-skipStartScreen) ;;
    *) fail 'Unknown Cyberpunk launch mode' ;;
esac
umask 077
unset DISPLAY WINEARCH
export WINEPREFIX=$HOME/cyberpunk-prefix VK_DRIVER_FILES=/a2000/benchmark.json
export SDL_VIDEO_DRIVER=wayland
export ALSA_CONFIG_PATH=/a2000/alsa.conf
export WINEDEBUG=-all,err+all,warn+vulkan
export WINEDLLOVERRIDES='mscoree,mshtml,winemenubuilder.exe,winex11.drv='
[[ ! -e $WINEPREFIX && ! -L $WINEPREFIX ]] || fail 'expected a fresh tmpfs Wine prefix'
mkdir -m 700 "$WINEPREFIX"
trap cleanup EXIT
trap 'exit 0' TERM INT
printf 'A2000: GAME BOOT Wine Wayland DXVK 3.2 vkd3d-proton 3.1\n'
timeout -k 2 40 wine wineboot.exe --init
timeout -k 2 10 wine reg.exe add 'HKCU\Software\Wine\Drivers' /v Graphics /d wayland /f
timeout -k 2 10 wine reg.exe add 'HKCU\Software\Wine\Drivers' /v Audio /d alsa /f
if [[ $dlss == yes ]]; then
    timeout -k 2 10 wine reg.exe add 'HKLM\Software\NVIDIA Corporation\Global\NGXCore' /v FullPath /d 'C:\windows\system32' /f
    timeout -k 2 10 wine reg.exe add 'HKLM\System\CurrentControlSet\Services\nvlddmkm\NGXCore' /v NGXPath /d 'C:\windows\system32' /f
fi
timeout -k 2 12 wineserver -w
system=$WINEPREFIX/drive_c/windows/system32
profile="$WINEPREFIX/drive_c/users/guest/AppData/Local/CD Projekt Red/Cyberpunk 2077"
[[ -d $system ]] || fail 'wineboot did not create system32'
install -d -m 700 "$profile" "$WINEPREFIX/drive_c/users/guest/Documents/CD Projekt Red/Cyberpunk 2077/benchmarkResults"
install -m 600 /a2000/win64/UserSettings.json "$profile/UserSettings.json"
install -m 644 /a2000/win64/*.dll "$system/"
export WINEDLLOVERRIDES="$WINEDLLOVERRIDES;dxgi,d3d11,d3d12,d3d12core,msvcp140,vcruntime140,vcruntime140_1=n"
if [[ $dlss == yes ]]; then
    for dll in nvapi64.dll nvofapi64.dll nvngx.dll _nvngx.dll; do
        [[ -s $system/$dll ]] || fail "missing DLSS runtime $dll"
    done
    export WINEDLLOVERRIDES="$WINEDLLOVERRIDES;nvapi64,nvofapi64,nvngx,_nvngx=n"
    export DXVK_ENABLE_NVAPI=1 DXVK_NVAPI_LOG_LEVEL=info
fi
export DXVK_LOG_LEVEL=info DXVK_LOG_PATH=none
export VKD3D_DEBUG=info
cd /game/bin/x64
# Launch the installed GOG executable directly. No launcher, saves, shader
# cache or host registry are required in the read-only installation.
WINEDEBUG="$WINEDEBUG,+loaddll" wine 'Z:\game\bin\x64\Cyberpunk2077.exe' "${args[@]}" &
pid=$!
printf '%d\n' "$pid" >"$XDG_RUNTIME_DIR/game.pid"
if [[ $dlss == yes ]]; then
    printf 'A2000: GAME EXEC pid=%d 1280x720 DLSS Auto RT off\n' "$pid"
else
    printf 'A2000: GAME EXEC pid=%d 1280x720 FSR2 Auto RT off\n' "$pid"
fi
status=0
wait "$pid" || status=$?
pid=
exit "$status"
