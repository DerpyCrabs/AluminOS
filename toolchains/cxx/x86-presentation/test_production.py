"""Execute actual x86 production functions on mind with controlled primitives."""
import importlib.util
import os
from pathlib import Path
import resource
import shutil
import socket
import subprocess
import tempfile
import unittest

HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('x86_presentation',HERE/'prepare.py')
prepare=importlib.util.module_from_spec(spec);spec.loader.exec_module(prepare)


def legacy_fixture():
    source=(prepare.ROOT/'toolchains/cxx/arm-browser/presentation-handoff/fixtures/compositor.cpp').read_text()
    substitutions=[('#define ALUMINOS_NATIVE_SURFACES 1\n',''),
        ('int m_queued_rasterization_tasks = 1,','int m_queued_rasterization_tasks = 2,'),
        ('assert(renderer.m_queued_rasterization_tasks == 1);','assert(renderer.m_queued_rasterization_tasks == 2);'),
        ('struct Player { template<class... T> void execute(T&&...) {} };','''static int snapshot_paints;
struct Player {
    template<class A, class B> void execute(A&&, B&&, Surface& target) {
        assert(reinterpret_cast<uintptr_t>(&target) == expected_producer && "snapshot paint uses superseded backing");
        ++snapshot_paints;
    }
    template<class A, class B> void execute(A&&, B&&, Gfx::PaintingSurface&) {}
};'''),
        ('    assert(writes == 4 && finishes == 4);','''    // Existing snapshot allowance: one queued callback does not block paint.
    {
        Surface front {8}, back {9};
        Renderer renderer;
        renderer.m_queued_rasterization_tasks = 1;
        renderer.m_backing_stores.front_store = {&front};
        renderer.m_backing_stores.back_store = {&back};
        renderer.m_backing_stores.front_bitmap_id = 8;
        renderer.m_backing_stores.back_bitmap_id = 9;
        expected_producer = reinterpret_cast<uintptr_t>(&back);
        renderer.m_presentation_callback = [](Gfx::IntRect viewport, i32 id) {
            assert(id == 9 && viewport.width == 640 && viewport.height == 480);
        };
        renderer.compositor_loop();
        assert(renderer.m_queued_rasterization_tasks == 2);
    }
    assert(snapshot_paints == 5 && writes == 0 && finishes == 0);''')]
    for old,new in substitutions:
        if source.count(old)!=1:raise ValueError('controlled shared fixture changed: '+old)
        source=source.replace(old,new)
    return source


class Production(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if socket.gethostname()!='lunarempire':raise RuntimeError('x86 executable regressions run on mind only')
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        cls.originals=Path(os.environ['ALUMINOS_X86_PRESENTATION_ORIGINALS']).resolve()
        root=prepare.ROOT/'target/x86-presentation';root.mkdir(parents=True,exist_ok=True)
        cls.out=Path(tempfile.mkdtemp(prefix='production-',dir=root))
        cls.compiler=shutil.which(os.environ.get('CXX','c++'))
        prepare.record(cls.out/'compiler.json',{'path':cls.compiler,'sha256':prepare.sha(Path(cls.compiler).resolve()),'version':subprocess.check_output([cls.compiler,'--version'],text=True)})

    def compile(self,directory,fixture,include,text):
        directory.mkdir();(directory/include).write_text(text);(directory/'fixture.cpp').write_text(fixture)
        binary=directory/'regression'
        with (directory/'build.log').open('wb') as log:
            subprocess.run([self.compiler,'-std=c++20','-O0','-Wall','-Wextra','-Werror','-I',str(directory),str(directory/'fixture.cpp'),'-o',str(binary)],stdout=log,stderr=subprocess.STDOUT,check=True)
        return binary

    def test_actual_legacy_compositor_handoff_and_unchanged_queue_allowance(self):
        source=self.originals/'RenderingThread.cpp';self.assertEqual(prepare.sha(source),prepare.COMPONENTS['renderer'][1])
        original=source.read_text();fixed=prepare.renderer(original)
        self.assertIn('while (m_queued_rasterization_tasks > 1 && !m_exit)',fixed)
        self.assertNotIn('ALUMINOS_NATIVE_SURFACES',fixed)
        guard='''                        if (!m_needs_present)
                            m_pending_viewport_rect = viewport_rect;'''
        variants={'original':original,'fixed':fixed,
            'wrong-threshold':fixed.replace('m_queued_rasterization_tasks > 1','m_queued_rasterization_tasks > 0'),
            'lost-viewport':fixed.replace(guard,'                        m_pending_viewport_rect = viewport_rect;')}
        for name,text in variants.items():
            directory=self.out/('renderer-'+name);binary=self.compile(directory,legacy_fixture(),'loop.inc',prepare.compositor(text))
            with (directory/'run.log').open('wb') as log:result=subprocess.run([str(binary)],stdout=log,stderr=subprocess.STDOUT)
            self.assertEqual(result.returncode==0,name=='fixed',(name,(directory/'run.log').read_text()))
        print('Retained x86 compositor old/fixed/mutation runs:',self.out)

    def test_actual_x86_document_uses_exact_shared_style_transform(self):
        source=self.originals/'Document.cpp';self.assertEqual(prepare.sha(source),prepare.COMPONENTS['document'][1])
        original=source.read_text();fixed=prepare.shadow.transform(original)
        fixture=(prepare.ROOT/'toolchains/cxx/shadow-invalidation/fixtures/style-walk.cpp').read_text()
        variants={'original':original,'fixed':fixed,'guard-only':original.replace(*prepare.shadow.TRANSFORMS[-1])}
        for name,text in variants.items():
            directory=self.out/('document-'+name);binary=self.compile(directory,fixture,'function.inc',prepare.shadow.function(text))
            for reason in ('inherited','custom','rebuild','unchanged'):
                with (directory/(reason+'.log')).open('wb') as log:result=subprocess.run([str(binary),reason],stdout=log,stderr=subprocess.STDOUT)
                expected=name=='fixed' or reason=='unchanged' or (name=='guard-only' and reason=='custom')
                self.assertEqual(result.returncode==0,expected,(name,reason))
        print('Retained x86 Document old/guard/fixed runs:',self.out)


if __name__=='__main__':unittest.main()
