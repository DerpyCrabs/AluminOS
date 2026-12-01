#!/usr/bin/env python3
"""Exercise the production clock arithmetic with deterministic time sources."""
from pathlib import Path
import subprocess

root = Path(__file__).resolve().parents[2]
output = root / 'target/board-network-clock-controls'
output.mkdir(parents=True, exist_ok=True)
arm = (root / 'board/qemu-virt/network.rs').read_text()
x86 = (root / 'board/qemu-q35/network.rs').read_text()
def item(source, signature):
    start = source.index(signature)
    depth = 0
    for end in range(source.index('{', start), len(source)):
        depth += (source[end] == '{') - (source[end] == '}')
        if depth == 0:
            return source[start:end+1]
    raise ValueError(signature)

fixture = Path(__file__).with_name('clock.rs').read_text()
fixture = fixture.replace('/* ARM CLOCK */', item(arm, 'pub struct Clock {') + '\n' + item(arm, 'impl Clock {'))
fixture = fixture.replace('/* X86 FIXTURE */', item(x86, 'pub fn elapsed_ns(') + '\n' + item(x86, 'pub fn wall_time('))
source = output / 'clock.rs'
source.write_text(fixture)
binary = output / 'clock'
subprocess.run(['rustc', '--edition=2024', '--test', '-C', 'opt-level=2', source, '-o', binary], check=True)
subprocess.run([binary], check=True)
