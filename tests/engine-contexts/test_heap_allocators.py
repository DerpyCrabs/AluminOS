"""Execute production allocator ownership with concurrent heap lifetimes."""
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'personality/browser-shell'))
import heap_context

class HeapOwnership(unittest.TestCase):
    def test_shared_types_have_private_mutable_blocks_and_retire_all_allocators(self):
        resource.setrlimit(resource.RLIMIT_CORE,(0,0))
        parent=ROOT/'target/engine-context-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(prefix='allocators-',dir=parent))
        fixture=(Path(__file__).parent/'fixtures/allocators.cpp').read_text()
        production=heap_context.CONTEXT
        variants=[('production',production,True),
            ('global-context',production.replace('static thread_local HeapAllocators*','static HeapAllocators*'),False),
            ('shared-type-blocks',production.replace('return allocator->allocate_owned_cell(heap);','(void)allocator; return allocate_owned_cell(heap);'),False)]
        for name,code,passes in variants:
            case=output/name;case.mkdir();(case/'test.cpp').write_text(fixture.replace('PRODUCTION_CONTEXT',code))
            with (case/'build.log').open('w') as log:
                subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-O2','-pthread','-Wall','-Wextra','-Werror',str(case/'test.cpp'),'-o',str(case/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
            with (case/'run.log').open('w') as log:
                result=subprocess.run([str(case/'test')],cwd=case,stdout=log,stderr=subprocess.STDOUT,timeout=30)
            self.assertEqual(result.returncode==0,passes,name)
        print('Retained allocator interleavings:',output)

if __name__=='__main__':unittest.main()
