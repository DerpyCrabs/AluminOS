"""Compile and execute the production embedding enqueue function, without a guest."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]

class PointerCoalescing(unittest.TestCase):
    def test_actual_pending_tail_preserves_edges_and_active_event(self):
        source=(ROOT/'personality/browser-shell/Embedding.cpp').read_text()
        start=source.index('u32 enqueue(u64 id, Web::InputEvent event)\n{')
        end=source.index('\n}\n',start)+2
        (ROOT/'target').mkdir(exist_ok=True)
        directory=Path(tempfile.mkdtemp(dir=ROOT/'target',prefix='pointer-enqueue-'))
        (directory/'enqueue.inc').write_text(source[start:end]+'\n')
        binary=directory/'test'
        command=[os.environ.get('CXX','c++'),'-std=c++20','-O2','-Wall','-Wextra','-Werror',
                 '-I',str(directory),str(Path(__file__).with_name('fixtures')/'pointer-enqueue.cpp'),'-o',str(binary)]
        with (directory/'build.log').open('w') as log:
            subprocess.run(command,check=True,stdout=log,stderr=subprocess.STDOUT)
        with (directory/'run.log').open('w') as log:
            subprocess.run([str(binary)],check=True,stdout=log,stderr=subprocess.STDOUT)
        self.assertIn('PASS actual embedding enqueue',(directory/'run.log').read_text())

if __name__=='__main__':unittest.main()
