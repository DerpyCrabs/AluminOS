from pathlib import Path
import os
import subprocess
import sys
import tempfile
import unittest

from generated import generate_files


class GeneratedOutputs(unittest.TestCase):
    def test_source_driven_pair_preserves_header_basename_and_unchanged_mtimes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'class.h'
            source.write_text('first definition')
            header, implementation = root / 'nv_push_class.h', root / 'nv_push_class.c'
            program = r'''import sys
from pathlib import Path
source, header, implementation = map(Path, sys.argv[1:])
header.write_text(source.read_text())
implementation.write_text('#include "' + header.name + '"\n')
'''
            command = [sys.executable, '-c', program, source, header, implementation]
            generate_files(command, [header, implementation])
            self.assertEqual(implementation.read_text(), '#include "nv_push_class.h"\n')
            for path in (header, implementation):
                os.utime(path, ns=(1000000000, 1000000000))
            generate_files(command, [header, implementation])
            self.assertEqual([p.stat().st_mtime_ns for p in (header, implementation)],
                             [1000000000, 1000000000])
            source.write_text('changed definition')
            generate_files(command, [header, implementation])
            self.assertEqual(header.read_text(), 'changed definition')
            self.assertNotEqual(header.stat().st_mtime_ns, 1000000000)
            self.assertEqual(implementation.stat().st_mtime_ns, 1000000000)

    def test_real_generator_keeps_unchanged_files_and_updates_changed_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            outputs = [root / 'one.rs', root / 'two.c']
            program = 'import sys;from pathlib import Path;Path(sys.argv[1]).write_text(sys.argv[3]);Path(sys.argv[2]).write_text("stable")'
            command = [sys.executable, '-c', program, *map(str, outputs), 'first']
            generate_files(command, outputs)
            for path in outputs: os.utime(path, ns=(1000000000, 1000000000))
            generate_files(command, outputs)
            self.assertTrue(all(p.stat().st_mtime_ns == 1000000000 for p in outputs))
            generate_files(command[:-1] + ['changed'], outputs)
            self.assertEqual(outputs[0].read_text(), 'changed')
            self.assertEqual(outputs[1].stat().st_mtime_ns, 1000000000)

    def test_failure_or_missing_output_does_not_publish_partial_set(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            outputs = [root / 'one', root / 'two']
            for path in outputs: path.write_text('old')
            for exit_code in (0, 1):
                program = f'import sys;from pathlib import Path;Path(sys.argv[1]).write_text("partial");sys.exit({exit_code})'
                with self.assertRaises((FileNotFoundError, subprocess.CalledProcessError)):
                    generate_files([sys.executable, '-c', program, *outputs], outputs)
                self.assertEqual([p.read_text() for p in outputs], ['old', 'old'])
