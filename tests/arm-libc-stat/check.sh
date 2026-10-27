#!/usr/bin/env bash
set -euo pipefail
[[ $(hostname -s) == spark-13c3 ]] || exit 2
ROOT=$(cd -- "$(dirname -- "$0")/../.." && pwd)
BASE=/home/crab/Projects/AluminOS-cxx-arm/browser-base
OUT=${1:?fresh output directory required}
[[ ! -e "$OUT" ]] || exit 2
mkdir -p "$OUT"
export LD_LIBRARY_PATH="$BASE/host/usr/lib/aarch64-linux-gnu"
for arch in aarch64 x86_64; do
 cmd=("$BASE/host/usr/lib/llvm-19/bin/clang" --target="$arch-unknown-aluminos" --sysroot="$BASE/sysroots/$arch" -nostdinc -isystem "$BASE/sysroots/$arch/usr/include" -isystem "$BASE/host/usr/lib/llvm-19/lib/clang/19/include" -I"$ROOT/personality/libc/include" -D_GNU_SOURCE=1 -std=c11 -Wall -Wextra -Werror -fsyntax-only "$ROOT/personality/libc/runtime/abi/target.c")
 printf '%q ' "${cmd[@]}" > "$OUT/$arch.command.txt"
 set +e
 "${cmd[@]}" > "$OUT/$arch.log" 2>&1
 code=$?
 set -e
 echo "$code" > "$OUT/$arch.status"
done
[[ $(cat "$OUT/aarch64.status") == 0 && $(cat "$OUT/x86_64.status") == 0 ]]
