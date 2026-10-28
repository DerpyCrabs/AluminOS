#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
cc=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++
[ "$(sha256sum "$cc" | cut -d' ' -f1)" = 4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1 ]
[ "$(sha256sum include/frg/sharded_slab.hpp | cut -d' ' -f1)" = e4d972e7ba6bd8a2b2f64b63cb74299746a2c44a6f492c37ad47045032009e8f ]
common=(-std=c++23 -pthread -ffreestanding -fno-builtin -march=armv8-a -mno-strict-align -mno-outline-atomics -fno-rtti -fno-exceptions -ftls-model=local-exec -ffunction-sections -fdata-sections -DFRG_HAVE_LIBC -include host/hosted-stdlib.h -Ihost -Iinclude)
for opt in O2 O3; do
 out="flags-${opt,,}"
 mkdir "$out"
 { date -u; uname -a; "$cc" --version; sha256sum "$cc" native-smoke.cpp main.cpp host/mlibc/allocator.hpp host/retention-log.h host/hosted-stdlib.h include/frg/sharded_slab.hpp; printf '%q ' "$cc" "-$opt" "${common[@]}" -c native-smoke.cpp -o "$out/native-smoke.o"; printf '\n'; } > "$out/provenance.txt"
 "$cc" "-$opt" "${common[@]}" -c native-smoke.cpp -o "$out/native-smoke.o" 2> "$out/build.log"
 "$cc" "-$opt" "${common[@]}" -S native-smoke.cpp -o "$out/native-smoke.assembly.txt" 2>> "$out/build.log"
 # Freestanding suppresses main's C linkage: compile its Linux entry point normally.
 "$cc" "-$opt" -std=c++23 -fno-rtti -fno-exceptions -c main.cpp -o "$out/main.o" 2>> "$out/build.log"
 "$cc" -pthread -static-libstdc++ -static-libgcc "$out/native-smoke.o" "$out/main.o" -o "$out/matched-control" 2>> "$out/build.log"
 objdump -drC "$out/native-smoke.o" > "$out/native-smoke.objdump.txt"
 objdump -dC "$out/matched-control" > "$out/linked.objdump.txt"
 nm -CS "$out/matched-control" > "$out/symbols.txt"
 { sha256sum "$out/matched-control" "$out/native-smoke.o" "$out/native-smoke.assembly.txt"; ldd "$out/matched-control"; readelf --version-info "$out/matched-control"; } >> "$out/provenance.txt"
done
# Original default-host O3 binary remains unchanged; dump it for comparison.
objdump -dC matched-control > default-o3.linked.objdump.txt
nm -CS matched-control > default-o3.symbols.txt
