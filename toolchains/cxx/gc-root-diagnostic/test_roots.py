"""Execute the actual transformed gather method; roots must never be filtered."""
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
spec = importlib.util.spec_from_file_location('gc_diagnostic', HERE/'prepare.py')
prepare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare)
package_spec = importlib.util.spec_from_file_location('gc_diagnostic_package', HERE/'package.py')
package = importlib.util.module_from_spec(package_spec)
package_spec.loader.exec_module(package)


def method(source):
    start = source.index(prepare.SIGNATURE)
    at = source.index('{', start)
    depth = 0
    for end in range(at, len(source)):
        depth += (source[end] == '{') - (source[end] == '}')
        if not depth:
            return source[start:end+1]
    raise ValueError('unterminated method')


class Roots(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        path = Path(os.environ['ALUMINOS_GC_HEAP_SOURCE'])
        if prepare.sha(path) != prepare.SOURCE:
            raise ValueError('explicit exact prepared Heap source required')
        cls.original = path.read_text()

    def test_only_diagnostic_statements_are_added(self):
        fixed = prepare.transform(self.original)
        restored = fixed.replace(prepare.HELPER, '')
        for stage in range(1, 6):
            restored = restored.replace('\n    trace_native_invalid_roots(roots, all_live_heap_blocks, '+str(stage)+');', '')
        self.assertEqual(restored, self.original)
        with self.assertRaises(ValueError): prepare.transform(fixed)

    def test_package_requires_unique_exact_member_and_preserves_order(self):
        before = [dict(name='Heap.cpp.o', sha256='old'), dict(name='Other.cpp.o', sha256='same')]
        after = [dict(name='Heap.cpp.o', sha256='new'), before[1]]
        package.delta(before, after, 'new')
        for bad in (list(reversed(after)), after[:1], before, [after[0], dict(name='Other.cpp.o', sha256='changed')]):
            with self.assertRaises(ValueError): package.delta(before, bad, 'new')

    def test_actual_gather_preserves_null_valid_invalid_and_origin(self):
        output = ROOT/'target/gc-root-diagnostic'
        output.mkdir(parents=True, exist_ok=True)
        run = Path(tempfile.mkdtemp(prefix='roots-', dir=output))
        fixed = prepare.transform(self.original)
        for name, source in [('original', method(self.original)), ('diagnostic', prepare.HELPER + method(fixed))]:
            directory = run/name
            directory.mkdir()
            (directory/'gather.inc').write_text(source)
            with (directory/'compile.log').open('wb') as log:
                subprocess.run([os.environ.get('CXX', 'c++'), '-std=c++20', '-O0', '-Wall', '-Wextra', '-Werror',
                    '-I'+str(directory), str(HERE/'fixtures/roots.cpp'), '-o', str(directory/'roots')], stdout=log, stderr=subprocess.STDOUT, check=True)
            with (directory/'result.log').open('wb') as log:
                result = subprocess.run([str(directory/'roots')], stdout=log, stderr=subprocess.STDOUT)
            if name == 'diagnostic': self.assertEqual(result.returncode, 0)
            else: self.assertNotEqual(result.returncode, 0, 'original has no diagnostic record')
        print('Retained exact gather and original/diagnostic execution:', run)


if __name__ == '__main__': unittest.main()
