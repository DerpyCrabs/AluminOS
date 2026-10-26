#!/usr/bin/env bash
set -euo pipefail
case "$(hostname)" in spark-a862|spark-acb5) ;; *) exit 2;; esac
ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"
echo '7ca8265d776950dd3cdfb8eab7ee33978d139125e09bcf2a3a4ff482b7d5728c  downloads/linux-bzImage' | sha256sum -c -
mkdir -p initrd/{proc,sys,dev}
clang --target=x86_64-linux-gnu -fuse-ld=lld -nostdlib -static -ffreestanding -fno-stack-protector -fno-pie -mno-sse -Os -Wl,-e,_start tests/linux-init.c -o initrd/init
find initrd -exec touch -h -d @1708646400 {} +
(cd initrd && find . -print0 | sort -z | cpio --null -o --reproducible --format=newc 2>/dev/null | gzip -n) >tests/linux-initrd.gz
args=(-L src/qemu-8.2.2/pc-bios -machine pc-q35-8.2 -accel tcg -smp 1 -cpu Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce -m 128 -display none -monitor none -no-reboot -serial stdio -device isa-debug-exit,iobase=0xf4,iosize=4 -kernel downloads/linux-bzImage -initrd tests/linux-initrd.gz -append 'console=ttyS0 rdinit=/init panic=-1')
printf '%q ' build/qemu-system-x86_64 "${args[@]}" >proof/linux-command.txt
printf '\n' >>proof/linux-command.txt
timeout 40 build/qemu-system-x86_64 "${args[@]}" >proof/linux.log 2>&1
python3 - <<'PY'
import re
from pathlib import Path
s=Path('proof/linux.log').read_text()
assert 'LINUX LAPIC-DEADLINE SLEEP PASS' in s
assert re.search(r'current_device\s+lapic-deadline',s)
counts=[int(n) for n in re.findall(r'LOC:\s+(\d+)',s)]
assert len(counts)==2 and counts[1]>counts[0],counts
print('Linux lapic-deadline: 20 sleeps; LOC',counts)
PY
sha256sum build/qemu-system-x86_64 downloads/linux-bzImage tests/linux-initrd.gz initrd/init src/qemu-8.2.2/pc-bios/{bios-256k.bin,vgabios-stdvga.bin} >proof/linux-artifacts.sha256
