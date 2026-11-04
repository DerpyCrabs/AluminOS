import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('sync_ffi', Path(__file__).with_name('sync-ffi.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class GeneratedHeaders(unittest.TestCase):
    def test_dependency_headers_and_unchanged_mtime(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'cargo'; source.mkdir()
            (source / 'header.h').write_text('real generated header')
            receipt = root / 'receipt.json'
            receipt.write_text(json.dumps({'exit_code': 0, 'build_scripts': {'dependency': str(source)}}))
            output = root / 'headers'
            module.sync(receipt, 'dependency', output, ['header.h'])
            header = output / 'header.h'
            before = header.stat().st_mtime_ns
            module.sync(receipt, 'dependency', output, ['header.h'])
            self.assertEqual(header.read_text(), 'real generated header')
            self.assertEqual(header.stat().st_mtime_ns, before)
            for invalid in ['../escaped.h', '/absolute.h']:
                with self.assertRaises(ValueError):
                    module.sync(receipt, 'dependency', output, [invalid])
            receipt.write_text(json.dumps({'exit_code': 1}))
            with self.assertRaises(ValueError):
                module.sync(receipt, 'dependency', output, ['header.h'])


if __name__ == '__main__':
    unittest.main()
