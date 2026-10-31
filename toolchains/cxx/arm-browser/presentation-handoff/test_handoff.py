"""Execute the production compositor loop with a controlled presentation wait.

Run on a remote runner. The native lease double rejects a retained reader just
as SurfacePool does; the loop, including command consumption, is unmodified.
"""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]


class PresentationHandoff(unittest.TestCase):
    def test_replacement_queued_while_waiting_precedes_next_native_write(self):
        source = Path(os.environ.get('HANDOFF_SOURCE', HERE / 'RenderingThread.cpp')).read_text()
        start = source.index('    void compositor_loop()\n')
        end = source.index('\nprivate:', start)
        artifact_root = ROOT / 'target/presentation-handoff'
        artifact_root.mkdir(parents=True, exist_ok=True)
        output = Path(tempfile.mkdtemp(prefix='run-', dir=artifact_root))
        fixture = (HERE / 'fixtures/compositor.cpp').read_text()
        (output / 'loop.inc').write_text(source[start:end])
        binary = output / 'compositor'
        with (output / 'build.log').open('w') as log:
            subprocess.run([os.environ.get('CXX', 'c++'), '-std=c++20', '-O0',
                            '-Wall', '-Wextra', '-Werror', '-I', str(output),
                            '-x', 'c++', '-', '-o', str(binary)], input=fixture,
                           text=True, stdout=log, stderr=subprocess.STDOUT, check=True)
        with (output / 'run.log').open('w') as log:
            subprocess.run([str(binary)], stdout=log, stderr=subprocess.STDOUT, check=True)
        self.assertIn('PASS compositor replacement handoff', (output / 'run.log').read_text())
        print('Retained compositor source/build/result:', output)


if __name__ == '__main__':
    unittest.main()
