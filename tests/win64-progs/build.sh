#!/usr/bin/env bash
set -euo pipefail
src=$(cd -- "$(dirname -- "$0")" && pwd)
out=${1:-target/win64-progs}
mkdir -p -- "$out"
for name in hello_pe tls_gs_test seh_guard xmm_context ntsync_bench mt_tls_bench valloc_stream_bench vk_triangle d3d11_triangle d3d12_triangle; do
    "${MINGW_CC:-x86_64-w64-mingw32-gcc}" -O2 -Wall -Wextra -ffreestanding \
        -fno-stack-protector -mno-stack-arg-probe -nostdlib -Wl,-e,mainCRTStartup \
        -Wl,--subsystem,console -Wl,--dynamicbase,--high-entropy-va -Wl,--no-insert-timestamp "$src/$name.c" -lkernel32 -luser32 \
        -o "$out/$name.exe"
    test -s "$out/$name.exe"
done
