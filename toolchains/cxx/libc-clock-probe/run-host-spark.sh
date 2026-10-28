#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
cc=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++
[ "$(sha256sum "$cc" | cut -d' ' -f1)" = 4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1 ]
{ date -u; uname -a; ldd --version; "$cc" --version; sha256sum "$cc" native-clock.cpp retention-log.h host-main.cpp host/include/aluminos/runtime-v1.h; } >host-provenance.txt
taskset -c 5 "$cc" -O2 -std=c++23 -Ihost/include -I. native-clock.cpp host-main.cpp -o host-clock 2>host-build.log
sha256sum host-clock >>host-provenance.txt
timeout 15 taskset -c 5 ./host-clock >host-raw.log 2>host-errors.log
