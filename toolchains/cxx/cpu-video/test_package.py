#!/usr/bin/env python3
import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location('cpu_package', Path(__file__).with_name('package.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def entry(name, body):
    header = f'{name:<16}{0:<12}{0:<6}{0:<6}{644:<8}{len(body):<10}`\n'.encode('ascii')
    assert len(header) == 60
    return header + body + (b'\n' if len(body) & 1 else b'')


class ArchiveIdentity(unittest.TestCase):
    def read(self, data):
        with tempfile.TemporaryDirectory(prefix='cpu-video-archive-') as directory:
            path = Path(directory) / 'test.a'
            path.write_bytes(data)
            return module.archive_members(path)

    def test_duplicate_occurrences_retain_independent_identity(self):
        rows = self.read(b'!<arch>\n' + entry('Color.cpp.o/', b'first') + entry('Color.cpp.o/', b'second'))
        self.assertEqual([r['name'] for r in rows], ['Color.cpp.o', 'Color.cpp.o'])
        self.assertNotEqual(rows[0]['sha256'], rows[1]['sha256'])

    def test_long_names_and_symbol_table(self):
        rows = self.read(b'!<arch>\n' + entry('/', b'symbols') + entry('//', b'ImmutableBitmap.cpp.o/\n') + entry('/0', b'object'))
        self.assertEqual([r['name'] for r in rows], ['ImmutableBitmap.cpp.o'])

    def test_truncated_member_and_invalid_header_reject(self):
        for data in [b'!<thin>\n', b'!<arch>\nshort', (b'!<arch>\n' + entry('Color.cpp.o/', b'body'))[:-2]]:
            with self.subTest(data=data), self.assertRaises(AssertionError):
                self.read(data)


if __name__ == '__main__':
    unittest.main()
