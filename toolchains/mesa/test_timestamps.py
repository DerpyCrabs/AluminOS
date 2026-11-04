"""Production timestamp conversion and nonblocking fence/query/present ordering."""
from pathlib import Path
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
class Timestamps(unittest.TestCase):
    def test_production_timestamp_conversion_and_poll(self):
        source=(ROOT/'toolchains/mesa/nvk_native_scene.c').read_text()
        production=source[source.index('VkResult aluminos_nvk_scene_render_ready('):source.index('VkResult aluminos_nvk_scene_present(')]
        fixture=(ROOT/'toolchains/mesa/fixtures/scene/timestamps.c').read_text().replace('/* PRODUCTION */',production)
        parent=ROOT/'target/gpu-timestamp-tests';parent.mkdir(exist_ok=True,parents=True)
        out=Path(tempfile.mkdtemp(dir=parent));(out/'test.c').write_text(fixture)
        with (out/'build.log').open('w') as log:
            subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror','-I'+str(ROOT/'toolchains/mesa'),str(out/'test.c'),'-o',str(out/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(out/'test')],check=True)
if __name__=='__main__':unittest.main()
