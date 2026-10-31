"""Execute the production assembly under its private name on an x86 Linux host."""
import os
import json
import platform
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(platform.machine() == "x86_64" and platform.system() == "Linux",
                     "requires native x86_64 Linux host")
class Memcpy(unittest.TestCase):
    def test_guarded_extents_alignments_bulk_and_sysv(self):
        archive = ROOT / "target" / "desktop-click-fix" / "x86-memcpy"
        archive.mkdir(parents=True, exist_ok=True)
        run = Path(tempfile.mkdtemp(prefix="run-", dir=archive))
        binary = run / "copy-tests"
        sources = [ROOT / "arch/x86_64" / name for name in
                   ["copy.S", "tests/copy-abi.S", "tests/copy.c"]]
        command = [os.environ.get("CC", "cc"), "-O2", "-Wall", "-Wextra",
                   "-Werror", "-fno-builtin", *map(str, sources), "-o", str(binary)]
        (run / "command.json").write_text(json.dumps(command, indent=2) + "\n")
        compiled = subprocess.run(command, capture_output=True, text=True)
        (run / "compile.log").write_text(compiled.stdout + compiled.stderr)
        compiled.check_returncode()
        symbols = subprocess.check_output(["nm", "--defined-only", str(binary)], text=True)
        self.assertFalse(any(line.split()[-1] == "memcpy" for line in symbols.splitlines()))
        result = subprocess.run([str(binary)], capture_output=True,
                                text=True, timeout=30)
        (run / "result.txt").write_text(result.stdout + result.stderr)
        result.check_returncode()
        self.assertIn("268 SysV/DF checks; null zero passed", result.stdout)


if __name__ == "__main__":
    unittest.main()
