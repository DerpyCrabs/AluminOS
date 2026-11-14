"""Exercise the production scene presentation waits with deterministic completion events."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class PresentWait(unittest.TestCase):
    def test_notification_order_and_timeout(self):
        source = (ROOT / 'toolchains/mesa/nvk_native_wsi_present.c').read_text()
        production = source[source.index('static VkResult wait_retired('):
                            source.index('static VkResult submit(')]
        fixture = (ROOT / 'toolchains/mesa/fixtures/scene/present_wait.c').read_text()
        fixture = fixture.replace('/* PRODUCTION */', production)
        parent = ROOT / 'target/gpu-present-wait-tests'
        parent.mkdir(exist_ok=True, parents=True)
        out = Path(tempfile.mkdtemp(dir=parent))
        (out / 'test.c').write_text(fixture)
        with (out / 'build.log').open('w') as log:
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            str(out / 'test.c'), '-o', str(out / 'test')],
                           stdout=log, stderr=subprocess.STDOUT, check=True)
        subprocess.run([str(out / 'test')], check=True)


if __name__ == '__main__':
    unittest.main()
