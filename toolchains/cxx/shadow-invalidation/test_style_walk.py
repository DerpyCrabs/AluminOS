"""Compile the real production style traversal with controlled node primitives."""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
spec = importlib.util.spec_from_file_location('shadow_prepare', HERE/'prepare.py')
prepare = importlib.util.module_from_spec(spec); spec.loader.exec_module(prepare)


class StyleWalk(unittest.TestCase):
    def test_production_shadow_subtree_invalidation(self):
        sdk = Path(os.environ['ALUMINOS_SHADOW_SDK']).resolve()
        source = sdk/'native-source/ladybird'/prepare.RELATIVE
        self.assertEqual(prepare.sha(source), prepare.SOURCE)
        base = ROOT/'target/shadow-invalidation'; base.mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(prefix='style-walk-', dir=base))
        original = source.read_text(); fixed = prepare.transform(original)
        variants = {'original': original, 'fixed': fixed,
                    'guard-only': original.replace(*prepare.TRANSFORMS[-1])}
        for name, text in variants.items():
            directory = out/name; directory.mkdir()
            (directory/'function.inc').write_text(prepare.function(text))
            executable = directory/'style-walk'
            with (directory/'compile.log').open('wb') as log:
                subprocess.run([os.environ.get('CXX', 'c++'), '-std=c++20', '-O0', '-Wall', '-Wextra', '-Werror',
                                '-I'+str(directory), str(HERE/'fixtures/style-walk.cpp'), '-o', str(executable)],
                               stdout=log, stderr=subprocess.STDOUT, check=True)
            for reason in ('inherited', 'custom', 'rebuild', 'unchanged'):
                with (directory/(reason+'.log')).open('wb') as log:
                    result = subprocess.run([str(executable), reason], stdout=log, stderr=subprocess.STDOUT)
                should_pass = name == 'fixed' or reason == 'unchanged' or (name == 'guard-only' and reason == 'custom')
                if should_pass:
                    self.assertEqual(result.returncode, 0, (directory/(reason+'.log')).read_text())
                    self.assertIn('PASS production Document style walk', (directory/(reason+'.log')).read_text())
                else:
                    self.assertNotEqual(result.returncode, 0, name+' must fail '+reason+' shadow propagation')
        self.assertEqual(prepare.sha(source), prepare.SOURCE, 'SDK is unchanged')
        print('Retained controlled source/function/compiler/results:', out)


if __name__ == '__main__': unittest.main()
