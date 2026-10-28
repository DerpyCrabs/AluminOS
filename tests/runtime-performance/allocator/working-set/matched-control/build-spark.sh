#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
cc=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++
[ "$(sha256sum "$cc" | cut -d' ' -f1)" = 4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1 ]
mkdir -p include
tar xzf accepted-frg-headers.tgz -C include
[ "$(sha256sum include/frg/sharded_slab.hpp | cut -d' ' -f1)" = e4d972e7ba6bd8a2b2f64b63cb74299746a2c44a6f492c37ad47045032009e8f ]
{ date -u; uname -a; "$cc" --version; sha256sum "$cc" native-smoke.cpp main.cpp host/mlibc/allocator.hpp host/retention-log.h include/frg/sharded_slab.hpp; } > provenance.txt
# One compiler invocation, one job. Static C++ runtime keeps transfer independent of libstdc++ version.
"$cc" -O3 -std=c++23 -pthread -static-libstdc++ -static-libgcc -Ihost -Iinclude native-smoke.cpp main.cpp -o matched-control 2>build.log
{ sha256sum matched-control; ldd matched-control; readelf --version-info matched-control; } >> provenance.txt
