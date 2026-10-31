"""Actual VM collector diagnostics must retain roots and identify source slots."""
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('vm_diagnostic', HERE/'vm_context.py')
vm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vm)


def collector(source):
    start = source.index('struct ExecutionContextRootsCollector :')
    end = source.index('\nvoid VM::gather_roots', start)
    return source[start:end]


class VM(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        path = Path(os.environ['ALUMINOS_GC_VM_SOURCE'])
        if vm.base.sha(path) != vm.VM_SOURCE: raise ValueError('exact prepared VM source required')
        cls.source = path.read_text()

    def test_actual_collector_preserves_pointer_and_reports_value_span(self):
        root = HERE.parents[2]/'target/gc-root-diagnostic'
        root.mkdir(parents=True, exist_ok=True)
        output = Path(tempfile.mkdtemp(prefix='vm-', dir=root))
        for name, source in [('original', self.source), ('diagnostic', vm.vm_transform(self.source))]:
            run = output/name
            run.mkdir()
            (run/'collector.inc').write_text(collector(source))
            command = [os.environ.get('CXX', 'c++'), '-std=c++20', '-O0', '-Wall', '-Wextra', '-Werror',
                '-I'+str(run), str(HERE/'fixtures/vm.cpp'), '-o', str(run/'vm')]
            if name == 'diagnostic': command.insert(1, '-DDIAGNOSTIC=1')
            with (run/'compile.log').open('wb') as log:
                subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
            with (run/'result.log').open('wb') as log:
                result = subprocess.run([str(run/'vm')], stdout=log, stderr=subprocess.STDOUT)
            if name == 'diagnostic': self.assertEqual(result.returncode, 0)
            else: self.assertNotEqual(result.returncode, 0, 'original does not report the invalid span entry')
        print('Retained original/diagnostic collector execution:', output)

    def test_actual_heap_membership_query_is_scoped_to_embedder_call(self):
        from test_roots import method
        original = Path(os.environ['ALUMINOS_GC_HEAP_SOURCE'])
        if vm.base.sha(original) != vm.base.SOURCE: raise ValueError('exact prepared Heap required')
        root = HERE.parents[2]/'target/gc-root-diagnostic'
        root.mkdir(parents=True, exist_ok=True)
        run = Path(tempfile.mkdtemp(prefix='query-', dir=root))
        source = vm.heap_transform(original.read_text())
        (run/'gather.inc').write_text(vm.BRIDGE + vm.base.HELPER + method(source))
        with (run/'compile.log').open('wb') as log:
            subprocess.run([os.environ.get('CXX', 'c++'), '-DCONTEXT_BRIDGE=1', '-std=c++20', '-O0', '-Wall', '-Wextra', '-Werror',
                '-I'+str(run), str(HERE/'fixtures/roots.cpp'), '-o', str(run/'query')], stdout=log, stderr=subprocess.STDOUT, check=True)
        with (run/'result.log').open('wb') as log:
            subprocess.run([str(run/'query')], stdout=log, stderr=subprocess.STDOUT, check=True)
        print('Retained actual scoped membership execution:', run)


if __name__ == '__main__': unittest.main()
