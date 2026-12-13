#!/usr/bin/env bash
set -euo pipefail
src=$(cd -- "$(dirname -- "$0")" && pwd)
out=${1:-target/win64-progs}
mkdir -p -- "$out"
cc=${MINGW_CC:-x86_64-w64-mingw32-gcc}
common=(-O2 -Wall -Wextra -ffreestanding -fno-stack-protector -mno-stack-arg-probe
    -nostdlib -Wl,--dynamicbase,--high-entropy-va -Wl,--no-insert-timestamp)
"$cc" "${common[@]}" -shared -Wl,-e,DllMain "$src/isolated_library.c" -lkernel32 \
    -Wl,--out-implib,"$out/libisolated_library.a" -o "$out/isolated_library.dll"
"$cc" "${common[@]}" -shared -Wl,-e,DllMain "$src/reject_attach.c" -lkernel32 -o "$out/reject_attach.dll"
for name in hello_pe gdi_input egl_display dwrite_fonts socket_iocp process_jobs isolated_child tls_gs_test seh_guard xmm_context ntsync_bench mt_tls_bench valloc_stream_bench vk_triangle d3d11_triangle d3d12_triangle; do
    libs=()
    case "$name" in
        gdi_input) libs+=(-lgdi32) ;;
        dwrite_fonts) libs+=(-ldwrite) ;;
        socket_iocp) libs+=(-lws2_32 -liphlpapi) ;;
        process_jobs) libs+=(-ladvapi32 -lole32 -loleaut32 -lversion) ;;
        isolated_child) libs+=("$out/libisolated_library.a") ;;
    esac
    "$cc" "${common[@]}" -Wl,-e,mainCRTStartup -Wl,--subsystem,console \
        "$src/$name.c" "${libs[@]}" -lkernel32 -luser32 -o "$out/$name.exe"
    test -s "$out/$name.exe"
done
