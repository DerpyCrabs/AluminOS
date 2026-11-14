"""Execute the production interrupt worker against a retained fake event owner."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]

class InterruptWorker(unittest.TestCase):
    def test_notification_race_retirement_progress_failure_and_join(self):
        source = (ROOT / 'toolchains/mesa/nvk_native_memory.c').read_text()
        production = source[source.index('static int service_interrupts('):source.index('static void destroy_device(')]
        fixture = (ROOT / 'toolchains/mesa/fixtures/scene/irq_worker.c').read_text().replace('/* PRODUCTION */', production)
        parent = ROOT / 'target/gpu-irq-worker-tests'
        parent.mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(dir=parent))
        (out / 'test.c').write_text(fixture)
        with (out / 'build.log').open('w') as log:
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-pthread', str(out / 'test.c'), '-o', str(out / 'test')], stdout=log, stderr=subprocess.STDOUT, check=True, timeout=60)
        with (out / 'run.log').open('w') as log:
            subprocess.run([str(out / 'test')], stdout=log,
                           stderr=subprocess.STDOUT, check=True, timeout=10)

if __name__ == '__main__':
    unittest.main()
