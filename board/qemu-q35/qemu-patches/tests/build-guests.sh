#!/usr/bin/env bash
set -euo pipefail
case "$(hostname)" in spark-a862|spark-acb5) ;; *) exit 2;; esac
cd -- "$(dirname -- "$0")"
clang --target=i386-none-elf -m32 -c start.S -o start.o
flags=(--target=i386-none-elf -m32 -ffreestanding -fno-pic -fno-pie -fno-stack-protector -mno-sse -O2)
for variant in normal off capability PAUSE RESET INIT RDTSCP; do
 define=(); file=guest
 case $variant in capability) define=(-DCAPABILITY_ONLY); file=capability;; off) define=(-DFEATURE_OFF); file=guest-off;; normal) ;; *) define=(-D"${variant}_TEST"); file=guest-$variant;; esac
 clang "${flags[@]}" "${define[@]}" -c guest.c -o "$file.o"
 ld.lld -m elf_i386 -T link.ld start.o "$file.o" -o "$file.elf"
done
