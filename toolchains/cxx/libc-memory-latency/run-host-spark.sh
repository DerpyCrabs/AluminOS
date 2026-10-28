#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
case "$(hostname)" in spark-1*|spark1) ;; *) echo 'Run on Spark1 only' >&2; exit 1;; esac
export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu
cc=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++
[ "$(sha256sum "$cc" | cut -d' ' -f1)" = 4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1 ]
flags=(-O2 -std=c++23 -Ihost/include -I.)
{ date -u; uname -a; ldd --version; "$cc" --version; printf '%q ' "$cc" "${flags[@]}" native-latency.cpp host-main.cpp -o host-memory-latency; printf '\n'; sha256sum "$cc" native-latency.cpp retention-log.h host-main.cpp host/include/aluminos/runtime-v1.h; } >host-provenance.txt
"$cc" "${flags[@]}" native-latency.cpp host-main.cpp -o host-memory-latency 2>host-build.log
sha256sum host-memory-latency >>host-provenance.txt
timeout 45 taskset -c 5 ./host-memory-latency >host-raw.log 2>host-errors.log
