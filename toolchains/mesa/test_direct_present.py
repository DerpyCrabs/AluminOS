"""Exercise the production direct-present command recorder with recorded Vulkan calls."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class DirectPresent(unittest.TestCase):
    def test_production_direct_copy(self):
        source = (ROOT / 'toolchains/mesa/nvk_native_scene.c').read_text()
        production = source[source.index('static bool record_direct_present_copy('):
                            source.index('VkResult aluminos_nvk_scene_submit(')]
        fixture = (ROOT / 'toolchains/mesa/fixtures/scene/direct_present.c').read_text()
        fixture = fixture.replace('/* PRODUCTION */', production)
        parent = ROOT / 'target/gpu-direct-present-tests'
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
