"""Run actual scene retirement and destructor admission against delayed notifiers."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = (ROOT/'toolchains/mesa/fixtures/scene/retirement.c').read_text()


class SceneRetirement(unittest.TestCase):
    def test_borrowed_owner_cannot_return_after_failed_destruction(self):
        source=(ROOT/'kernel/src/mesa_scene.rs').read_text()
        start=source.index("impl Drop for SceneRenderer<'_> {")
        production=source[start:source.index('\n}',start)+2]
        fixture=(ROOT/'toolchains/mesa/fixtures/scene/retirement_owner.rs').read_text()
        parent=ROOT/'target/gpu-scene-retirement-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent))
        symbol = next(line for line in source.splitlines() if 'fn aluminos_nvk_scene_destroy(' in line)
        extern_block = source[:source.index(symbol)].rsplit('\n', 1)[0].splitlines()
        opening = next(line for line in reversed(extern_block) if line.startswith('unsafe extern "C" {'))
        declaration = '\n'.join((opening, symbol, '}'))
        (out/'owner.rs').write_text(fixture.replace('/* PRODUCTION_DROP */',production)
                                   .replace('/* DESTROY_DECLARATION */',declaration))
        subprocess.run(['cc','-std=c11','-Wall','-Werror','-c',ROOT/'toolchains/mesa/fixtures/scene/destroy_stub.c',
                        '-o',out/'destroy.o'],check=True)
        subprocess.run(['rustc','--edition=2024',str(out/'owner.rs'),'-Clink-arg='+str(out/'destroy.o'),'-o',str(out/'owner')],check=True)
        env=os.environ.copy()
        env.pop('ALUMINOS_SCENE_DESTROY_FAILURE',None)
        subprocess.run([str(out/'owner')],env=env,check=True,timeout=10)
        failed=subprocess.run([str(out/'owner')],env=dict(env,ALUMINOS_SCENE_DESTROY_FAILURE='1'),timeout=10)
        self.assertEqual(failed.returncode,17)

    def test_notifications_multi_output_and_quarantined_destroy(self):
        source=(ROOT/'toolchains/mesa/nvk_native_scene.c').read_text()
        retire=source[source.index('static VkResult wait_scene('):source.index('static void destroy_surface(')]
        # Execute the real destructor admission; replace only the resource-free
        # tail with a counter so every prohibited early cleanup is observable.
        start=source.index('VkResult aluminos_nvk_scene_destroy(')
        gate=source[start:source.index('   if (s->device) {',start)]+'   freed++;return VK_SUCCESS;\n}\n'
        parent=ROOT/'target/gpu-scene-retirement-tests';parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent))
        (out/'test.c').write_text(FIXTURE.replace('/* RETIRE */',retire).replace('/* DESTROY_GATE */',gate))
        with (out/'build.log').open('w') as log:
            subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror',str(out/'test.c'),'-o',str(out/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(out/'test')],check=True,timeout=10)

if __name__=='__main__':unittest.main()
