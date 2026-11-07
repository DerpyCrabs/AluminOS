import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class NativeCompilerScopes(unittest.TestCase):
    def test_parallel_compilation_and_panic_isolation(self):
        root = Path(__file__).resolve().parents[2]
        parent = root / 'target/mesa-runtime-tests'
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out = Path(directory)
            production = (root / 'kernel/src/mesa_runtime.rs').read_text()
            for dependency in ('aluminos_mesa_native_nak', 'aluminos_mesa_native_nil'):
                production = production.replace(f'extern crate {dependency};', '')
            (out / 'production.rs').write_text(production)
            fixture = Path(__file__).with_name('fixtures') / 'mesa_runtime.rs'
            (out / 'test.rs').write_text(fixture.read_text())
            for features in ([], ['--cfg', 'feature="native-smp"']):
                subprocess.run([os.environ.get('RUSTC', 'rustc'), '--edition=2024', '--test', *features, str(out / 'test.rs'), '-o', str(out / 'test')], check=True)
                subprocess.run([str(out / 'test')], check=True, timeout=15)


if __name__ == '__main__':
    unittest.main()
