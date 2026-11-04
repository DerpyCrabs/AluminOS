from pathlib import Path
import os
import subprocess
import sys
import tempfile
import unittest

from generated import generate_files


class GeneratedOutputs(unittest.TestCase):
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
