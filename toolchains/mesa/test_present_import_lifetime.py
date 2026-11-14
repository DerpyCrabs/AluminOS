"""Verify production present image import and release resource ownership."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class PresentImportLifetime(unittest.TestCase):
    def test_direct_import_avoids_views_and_descriptors(self):
        source = (ROOT / 'toolchains/mesa/nvk_native_scene.c').read_text()
        production = source[source.index('static void destroy_surface('):
                            source.index('VkResult aluminos_nvk_scene_destroy(')]
        production += source[source.index('VkResult aluminos_nvk_scene_release('):
                             source.index('VkResult aluminos_nvk_scene_upload(')]
        production += source[source.index('VkResult aluminos_nvk_scene_import_present('):
                             source.index('VkResult aluminos_nvk_scene_render_ready(')]
        fixture = (ROOT / 'toolchains/mesa/fixtures/scene/present_import_lifetime.c').read_text()
        parent = ROOT / 'target/gpu-present-import-tests'
        parent.mkdir(exist_ok=True, parents=True)
        out = Path(tempfile.mkdtemp(dir=parent))
        (out / 'test.c').write_text(fixture.replace('/* PRODUCTION */', production))
        with (out / 'build.log').open('w') as log:
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            str(out / 'test.c'), '-o', str(out / 'test')],
                           stdout=log, stderr=subprocess.STDOUT, check=True)
        subprocess.run([str(out / 'test')], check=True)


if __name__ == '__main__':
    unittest.main()
