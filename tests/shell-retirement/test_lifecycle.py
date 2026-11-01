"""Actual teardown source with instrumented completion/GC/barrier boundaries; mind only."""
import hashlib
import json
from pathlib import Path
import resource
import shutil
import socket
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[2]
HERE=Path(__file__).resolve().parent
OLD='''        m_page->top_level_traversable()->destroy_top_level_traversable();'''
# Exact public lifecycle repair; the frozen original remains a negative preimage.
ASYNC='''        // Keep descendant documents active until their queued cleanup finishes.
        // Destroying the top-level first strands their tasks and timer roots.
        auto traversable=m_page->top_level_traversable();
        if (auto document=traversable->active_document(); document && document->is_fully_active()) {
            document->destroy_a_document_and_its_descendants(GC::create_function(heap(),[traversable] {
                traversable->destroy_top_level_traversable();
            }));
        } else {
            traversable->destroy_top_level_traversable();
        }'''

def function(text,anchor):
    if text.count(anchor)!=1:raise ValueError('unique production method required: '+anchor)
    start=text.index(anchor);body=text.index('{',start);depth=1;end=body+1
    while depth:
        depth+=(text[end]=='{')-(text[end]=='}');end+=1
    return text[start:end]+'\n'

class Lifecycle(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if socket.gethostname()!='lunarempire':raise RuntimeError('host lifecycle executable requires mind')
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        base=ROOT/'target/shell-retirement';base.mkdir(parents=True,exist_ok=True)
        cls.out=Path(tempfile.mkdtemp(prefix='actual-source-',dir=base));print('Retained actual-source lifecycle fixture:',cls.out,flush=True)
        cls.compiler=shutil.which('c++')
        cls.close=function((ROOT/'personality/browser-shell/ShellView.cpp').read_text(),'void ShellView::close()')
        text=(ROOT/'personality/browser-shell/Embedding.cpp').read_text()
        cls.embedding=''.join(function(text,a)for a in ('uint32_t aluminos_shell_v1_close(','void schedule_retirement_barriers()','void aluminos_shell_v1_collect_retired_at_boundary()'))
        pins=json.loads((HERE/'fixtures/source-pins.json').read_text())
        assert hashlib.sha256((HERE/'fixtures/upstream.inc').read_bytes()).hexdigest()==pins['fixture_sha256']
        cls.original=(HERE/'fixtures/original-close.inc').read_text()
        assert cls.original.count(OLD)==1
        cls.async_close=cls.original.replace(OLD,ASYNC)
        paths=[ROOT/'personality/browser-shell/ShellView.cpp',ROOT/'personality/browser-shell/Embedding.cpp',*sorted((HERE/'fixtures').iterdir()),Path(cls.compiler).resolve()]
        (cls.out/'inputs.json').write_text(json.dumps({str(p):hashlib.sha256(p.read_bytes()).hexdigest()for p in paths},indent=2)+'\n')
        (cls.out/'compiler.txt').write_text(subprocess.check_output([cls.compiler,'--version'],text=True))
        cls.original_binary=cls.compile('original',cls.original)
        cls.counterfactual_binary=cls.compile('production',cls.close)

    @classmethod
    def compile(cls,name,close):
        out=cls.out/name;out.mkdir()
        for file in ('lifecycle.cpp','upstream.inc'):shutil.copyfile(HERE/'fixtures'/file,out/file)
        (out/'close.inc').write_text(close);(out/'embedding.inc').write_text(cls.embedding)
        argv=[cls.compiler,'-std=c++23','-O0','-g0','-Wall','-Wextra',str(out/'lifecycle.cpp'),'-o',str(out/'test')]
        (out/'command.json').write_text(json.dumps(argv,indent=2)+'\n')
        with(out/'build.log').open('wb')as log:subprocess.run(argv,stdout=log,stderr=subprocess.STDOUT,check=True)
        return out/'test'

    def case(self,binary,case,expected=0):
        with(binary.parent/(case+'.log')).open('wb')as log:result=subprocess.run([str(binary),case],stdout=log,stderr=subprocess.STDOUT,timeout=5)
        self.assertEqual(result.returncode,expected,(binary,case))

    def test_production_change_is_only_public_descendant_destruction(self):
        self.assertEqual(self.close,self.async_close)

    def test_no_child_retirement_and_distinct_fault_stages(self):
        for binary in (self.original_binary,self.counterfactual_binary):
            for case in ('clean','callback','collector','barrier','foreign','no-document','inactive','fifo'):self.case(binary,case)

    def test_original_top_level_close_leaves_child_task_and_timer(self):
        self.case(self.original_binary,'descendant',42)
        self.case(self.counterfactual_binary,'descendant')

    def test_async_close_cannot_claim_stopped_before_destruction(self):
        self.case(self.counterfactual_binary,'async-boundary')

    def test_parent_must_not_destroy_before_public_descendant_tasks(self):
        self.case(self.counterfactual_binary,'descendant-order')

if __name__=='__main__':unittest.main()
