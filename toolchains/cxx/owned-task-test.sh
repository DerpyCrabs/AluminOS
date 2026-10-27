#!/usr/bin/env bash
set -euo pipefail
[[ $(hostname -s) == spark-a862 ]] || { echo 'Spark 2 only' >&2; exit 1; }
work=${CXX_WORK:-$HOME/Projects/AluminOS-cxx-entry}
export LD_LIBRARY_PATH="$work/host/usr/lib/aarch64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
src="$work/native-source/ladybird"
out="$work/build/owned-task-host-test"
# Intentionally a Linux HOST test of production capture ownership, not a target
# binary. No target predefined macros, target archive, sysroot or service stubs.
"$work/host/usr/lib/llvm-19/bin/clang++" -std=c++23 -O1 -g \
    -I "$src" -I "$src/Libraries" -I "$src/Libraries/AluminOSBrowser/include" \
    "$work/recipe/toolchains/cxx/owned-task-test.cpp" -o "$out"
"$out"
echo 'Host-only owned capture checks passed: deferred construction, cancellation destruction, run then release; not native execution.'
