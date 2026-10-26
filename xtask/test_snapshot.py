#!/usr/bin/env python3
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from snapshot import snapshot, verify


class SnapshotTests(unittest.TestCase):
    def test_exact_frozen_bytes_and_isolated_invocations(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'project'
            source.mkdir()
            (source / 'Cargo.lock').write_text('locked bytes')
            (source / 'target').mkdir()
            (source / 'target' / 'stale').write_text('excluded')
            (source / '.cargo').mkdir()
            (source / '.cargo' / 'config.toml').write_text('config bytes')
            (source / 'kernel' / 'src' / 'target').mkdir(parents=True)
            (source / 'kernel' / 'src' / 'target' / 'real.rs').write_text('real source')
            snapshot(source, root / 'one', root / 'one.json')
            (source / 'Cargo.lock').write_text('changed during another invocation')
            snapshot(source, root / 'two', root / 'two.json')
            first = json.loads((root / 'one.json').read_text())['files']
            self.assertEqual(first, {name: hashlib.sha256((root / 'one' / name).read_bytes()).hexdigest()
                                     for name in ['Cargo.lock', '.cargo/config.toml', 'kernel/src/target/real.rs']})
            self.assertEqual((root / 'one' / 'Cargo.lock').read_text(), 'locked bytes')
            self.assertNotEqual(first, json.loads((root / 'two.json').read_text())['files'])
            self.assertEqual((root / 'one' / 'Cargo.lock').stat().st_mode & 0o222, 0)
            verify(root / 'one', root / 'one.json')
            changed = root / 'one' / 'Cargo.lock'
            changed.chmod(0o600)
            changed.write_text('unexpected mutation')
            with self.assertRaises(ValueError):
                verify(root / 'one', root / 'one.json')
            with self.assertRaises(FileExistsError):
                snapshot(source, root / 'one', root / 'one.json')

    def test_rejects_external_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'project'
            source.mkdir()
            (source / 'outside').symlink_to('/etc/passwd')
            with self.assertRaises(ValueError):
                snapshot(source, root / 'copy', root / 'manifest.json')


if __name__ == '__main__':
    unittest.main()
