"""Exercise the prepared context constructor and VM root collector before bytecode entry."""
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('context_vm', HERE/'vm_context.py')
vm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vm)
context_spec = importlib.util.spec_from_file_location('initialize_context', HERE/'context_initialization.py')
context = importlib.util.module_from_spec(context_spec)
context_spec.loader.exec_module(context)
HEADER = 'e399bde50ef47333aa555b2886e72e6aaa2c3d05cb72e8860b663cce322d8792'


def method(source, anchor):
    start = source.index(anchor)
    assert source.count(anchor) == 1
    opening = source.index('{', start)
    depth = 0
    for end in range(opening, len(source)):
        depth += (source[end] == '{') - (source[end] == '}')
        if not depth:
            return source[start:end+1]
    raise ValueError('unterminated production constructor')


class ContextInitialization(unittest.TestCase):
    def test_constants_cannot_expose_stack_poison_to_the_actual_vm_collector(self):
        sdk = Path(os.environ['ALUMINOS_JS_SOURCE'])
        header = sdk/'Runtime/ExecutionContext.h'
        self.assertEqual(vm.base.sha(header), HEADER)
        source = header.read_text()
        constructor = method(source, 'ALWAYS_INLINE ExecutionContext(')
        fixed = method(context.transform(source), 'ALWAYS_INLINE ExecutionContext(')
        original_vm = sdk/'Runtime/VM.cpp'
        self.assertEqual(vm.base.sha(original_vm), vm.VM_SOURCE)
        production = original_vm.read_text()
        collector = production[production.index('struct ExecutionContextRootsCollector :'):production.index('\nvoid VM::gather_roots')]
        nanbox = sdk.parent/'LibGC/NanBoxedValue.h'
        self.assertEqual(vm.base.sha(nanbox), '2267f01560282de37b0e25c94c291629ce648703c58152f6edde6f6021721c24')
        # Keep the actual tagging and pointer extraction; only provide the
        # surrounding container/types in the standalone executable fixture.
        nanbox_source = '\n'.join(line for line in nanbox.read_text().splitlines()
                                  if not line.startswith('#include') and line != '#pragma once')
        root = HERE.parents[2]/'target/gc-context-initialization'
        root.mkdir(parents=True, exist_ok=True)
        output = Path(tempfile.mkdtemp(prefix='context-', dir=root))
        for name, constructor_source in [('original', constructor), ('initialized', fixed)]:
            run = output/name
            run.mkdir()
            (run/'constructor.inc').write_text(constructor_source)
            (run/'collector.inc').write_text(collector)
            (run/'nanbox.inc').write_text(nanbox_source)
            command = [os.environ.get('CXX', 'c++'), '-std=c++20', '-O0', '-Wall', '-Wextra', '-Werror',
                       '-I'+str(run), str(HERE/'fixtures/context.cpp'), '-o', str(run/'context')]
            with (run/'compile.log').open('wb') as log:
                subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
            for registers, constants, arguments in [(0, 0, 0), (2, 0, 1), (2, 2, 2), (0, 3, 0)]:
                with (run/f'{registers}-{constants}-{arguments}.log').open('wb') as log:
                    result = subprocess.run([str(run/'context'), str(registers), str(constants), str(arguments)],
                                            stdout=log, stderr=subprocess.STDOUT)
                if name == 'original' and constants:
                    self.assertNotEqual(result.returncode, 0, 'original exposes untouched constant slots')
                else:
                    self.assertEqual(result.returncode, 0)
        print('Retained actual constructor/tagging/VM collector execution:', output)


if __name__ == '__main__': unittest.main()
