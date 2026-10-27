"""Prepare a disposable Spark-only harness for a diagnostic, never acceptance.

Reuse the exact independently linked ELF; retain original kernel source manifest
separately from this host-harness snapshot. No kernel build or host suite repeats.
"""
import hashlib
from pathlib import Path
import shutil
import sys
root, linked = map(Path, sys.argv[1:3])
expected = sys.argv[3]
elf = linked / sys.argv[4]
assert hashlib.sha256(elf.read_bytes()).hexdigest() == expected
proof = root / 'diagnostic-linked-input'
proof.mkdir()
for name in ['source-manifest.json', 'final-source-delta.json', 'actual-link.log', 'actual-layout.log']:
    shutil.copyfile(linked / name, proof / name)
shutil.copyfile(elf, proof / 'kernel.elf')
(proof / 'kernel.elf').chmod(0o444)
p = root / 'xtask/src/main.rs'
s = p.read_text()
a = s.index('    let mut cmd = Command::new("rustup");', s.index('fn build('))
b = s.index('    if case == ImageCase::Cxx {\n        let retained', a)
s = s[:a] + '''    assert_eq!(case, ImageCase::Browser);
    let kernel = root.join("diagnostic-linked-input/kernel.elf");
    verify(&kernel, "''' + expected + '''")?;
    fs::write(output.join("build-command.txt"), "DIAGNOSTIC: reused frozen linked ELF; no build. Original kernel source manifest in diagnostic-linked-input; invocation source manifest describes host harness.\\n")?;
''' + s[b:]
s = s.replace('if action == "test" || action == "host-test" {', 'if action == "host-test" {', 1)
p.write_text(s)
# A single timed capture is diagnostic only. The unchanged pixel checker and
# unconditional browser acceptance error cannot turn it into a passing result.
p = root / 'xtask/src/qmp.rs'
s = p.read_text()
assert s.count('if display::ready(&serial)') == 1
s = s.replace('if display::ready(&serial)', 'if (display::ready(&serial) || (started.elapsed() >= Duration::from_secs(45) && shots == 0))')
p.write_text(s)
(root / 'DIAGNOSTIC.txt').write_text('No acceptance. Host suites skipped; linked ELF reused with exact SHA256. One diagnostic screenshot after 45 seconds, otherwise existing bounded QMP pump. Original kernel provenance retained independently.\n')
