#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
cc=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++
source=mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312
{ date -u; uname -a; ldd --version | head -1; sha256sum "$cc" mimalloc-v2.5.2.tar.gz include/frg/sharded_slab.hpp alternatives.cpp; "$cc" --version; cat /sys/devices/system/cpu/cpu5/cache/index*/size; } > provenance.txt
[ "$(sha256sum "$cc" | cut -d' ' -f1)" = 4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1 ]
[ "$(sha256sum include/frg/sharded_slab.hpp | cut -d' ' -f1)" = e4d972e7ba6bd8a2b2f64b63cb74299746a2c44a6f492c37ad47045032009e8f ]
taskset -c 5 "$cc" -x c -O3 -DNDEBUG -DMI_STATIC_LIB -I"$source/include" -c "$source/src/static.c" -o mimalloc.o 2>build.log
taskset -c 5 "$cc" -O3 -std=c++23 -pthread -Iinclude -I"$source/include" alternatives.cpp mimalloc.o -o alternatives 2>>build.log
sha256sum mimalloc.o alternatives >> provenance.txt
: > samples.csv
: > checks.txt
for mib in 1 16 128 512; do
 for burst in 0 1; do
  for inside in 0 1; do
   for backend in 0 1 2; do
    timeout 25 taskset -c 5 ./alternatives "$backend" "$mib" "$burst" "$inside" >>samples.csv 2>>checks.txt
   done
  done
 done
done
