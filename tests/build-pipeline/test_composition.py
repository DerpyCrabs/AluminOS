"""Run on Mind/Spark: python3 -m unittest discover -s tests/build-pipeline -p test_composition.py."""
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]

class CompositionTests(unittest.TestCase):
    def test_admission_matches_transitive_machine_closure(self):
        features = tomllib.loads((ROOT/'kernel/Cargo.toml').read_text())['features']
        closure = set()
        def visit(name):
            if name in closure:
                return
            closure.add(name)
            for dependency in features[name]:
                if dependency in features:
                    visit(dependency)
        visit('machine-mind')
        source = (ROOT/'kernel/machine_composition.rs').read_text()
        constants = source.split('pub const MIND_FEATURES: &[&str] = &[', 1)[1].split('];', 1)[0]
        admitted = re.findall(r'"([A-Z0-9_]+)"', constants)
        self.assertEqual(len(admitted), len(set(admitted)))
        self.assertEqual(set(admitted), {name.upper().replace('-', '_') for name in closure})

    def test_real_guard_accepts_and_rejects_compositions(self):
        artifacts = ROOT/'target/composition-tests'
        artifacts.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=artifacts) as directory:
            binary = Path(directory)/'composition-tests'
            subprocess.run(['rustc', '--edition=2024', '--test', str(ROOT/'kernel/machine_composition.rs'), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True)

    def test_guard_precedes_native_input_side_effects(self):
        source = (ROOT/'kernel/build.rs').read_text()
        self.assertLess(source.index('machine_composition::validate('), source.index('    nvidia_firmware();'))

if __name__ == '__main__':
    unittest.main()
