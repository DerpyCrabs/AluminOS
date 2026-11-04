import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from check_nak import prepare_nak
from target_nak_rust import generate_headers, manifest


class NakIncremental(unittest.TestCase):
    def test_preparation_preserves_dependencies_but_publishes_changes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / 'source'; source.mkdir()
            output = root / 'output'
            text = '// SPDX-License-Identifier: MIT\npub const VALUE: u32 = 1;\n'
            (source / 'lib.rs').write_text(text)
            prepare_nak(source, output)
            before = {p.name: p.read_bytes() for p in output.iterdir()}
            for path in output.iterdir(): os.utime(path, ns=(1000000000, 1000000000))
            prepare_nak(source, output)
            self.assertEqual(before, {p.name: p.read_bytes() for p in output.iterdir()})
            self.assertTrue(all(p.stat().st_mtime_ns == 1000000000 for p in output.iterdir()))
            (source / 'lib.rs').write_text(text.replace('= 1', '= 2'))
            prepare_nak(source, output)
            self.assertIn(b'= 2;', (output / 'lib.rs').read_bytes())
            self.assertEqual((output / 'runtime.rs').stat().st_mtime_ns, 1000000000)

    def test_failed_header_generation_does_not_publish_partial_results(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / 'headers'; output.mkdir()
            (output / 'lib.rs').write_text('old')
            def fail(source, destination, env):
                destination.mkdir()
                (destination / 'lib.rs').write_text('partial')
                raise ValueError('generator failed')
            with patch('target_nak_rust._generate_headers', side_effect=fail):
                with self.assertRaises(ValueError): generate_headers(Path('source'), output, {})
            self.assertEqual((output / 'lib.rs').read_text(), 'old')

    def test_complete_manifest_has_stable_mtime(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            suffix = '\n[workspace]\n[profile.release]\nopt-level = 3\n'
            manifest(output, 'nak', suffix=suffix)
            path = output / 'Cargo.toml'
            os.utime(path, ns=(1000000000, 1000000000))
            manifest(output, 'nak', suffix=suffix)
            self.assertEqual(path.stat().st_mtime_ns, 1000000000)
            self.assertEqual(path.read_text().count('[workspace]'), 1)
