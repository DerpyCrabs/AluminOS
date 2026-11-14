"""Behavioral packaging fixture; run on Mind with unittest."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('packager', Path(__file__).with_name('package-engine.py'))
p = importlib.util.module_from_spec(spec)
spec.loader.exec_module(p)

class CacheTest(unittest.TestCase):
    def test_reuse_invalidation_and_snapshot(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            compiler = root/'host/usr/lib/llvm-19/bin/clang++'
            source = root/'personality/libc/runtime/bridge/allocator.cpp'
            header = root/'header.h'
            for path in (compiler, source, header):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('original')
            calls, works = [], []
            def run(label, argv, cwd):
                calls.append(argv)
                Path(argv[argv.index('-o')+1]).write_text(header.read_text())
                Path(argv[argv.index('-MF')+1]).write_text(f'object: {source} {header}\n')
            def derive(entry, archive, bridge, work):
                works.append(work)
                (work/'include').mkdir(parents=True, exist_ok=True)
                for name in ('libc.a', 'allocator-bridge.o', 'manifest.json'):
                    (work/name).write_bytes(bridge.read_bytes())
                return work/'libc.a', work/'allocator-bridge.o', work/'manifest.json'
            with patch.object(p, 'ROOT', root), patch.object(p, 'recipe', return_value=['cc']), patch.object(p, 'derive', side_effect=derive):
                def invoke(n):
                    output = root/str(n)
                    output.mkdir(exist_ok=True)
                    return p.allocator_inputs(root, output, run)
                first = invoke(1)
                invoke(2)
                invoke(2)  # Resume the same package after an interrupted later stage.
                self.assertEqual(len(calls), 1)
                self.assertEqual(works[0], works[1])
                header.write_text('changed')
                third = invoke(3)
                self.assertEqual(len(calls), 2)
                self.assertEqual(first[1].read_text(), 'original')
                self.assertEqual(third[1].read_text(), 'changed')
                compiler.write_text('changed')
                invoke(4)
                self.assertEqual(len(calls), 3)

if __name__ == '__main__':
    unittest.main()
