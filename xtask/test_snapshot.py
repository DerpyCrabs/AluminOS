#!/usr/bin/env python3
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from snapshot import snapshot, verify, record


class SnapshotTests(unittest.TestCase):
    def test_file_changed_during_hashing_is_not_cached(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'src'
            source.mkdir()
            path = source / 'main.rs'
            path.write_text('first')
            original = hashlib.file_digest
            def mutate(stream, algorithm):
                digest = original(stream, algorithm)
                path.write_text('changed during hashing')
                return digest
            with patch('snapshot.hashlib.file_digest', side_effect=mutate):
                with self.assertRaisesRegex(ValueError, 'source changed while hashing'):
                    record(source, root/'manifest.json')
            self.assertFalse((source/'target/xtask/source-digests.json').exists())

    def test_digest_reuse_still_detects_restored_mtime_and_replaced_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'src'
            source.mkdir()
            path = source / 'main.rs'
            path.write_text('first')
            manifest = root / 'manifest.json'
            record(source, manifest)
            with patch('snapshot.digest_file', side_effect=AssertionError('unchanged file rehashed')):
                record(source, manifest)
                verify(source, manifest)
            before = path.stat()
            path.write_text('other')
            os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
            with self.assertRaisesRegex(ValueError, "changed=.*main.rs"):
                verify(source, manifest)
            record(source, manifest)
            replacement = source / 'replacement'
            replacement.write_text('third')
            os.utime(replacement, ns=(before.st_atime_ns, before.st_mtime_ns))
            replacement.replace(path)
            with self.assertRaises(ValueError): verify(source, manifest)
            record(source, manifest)
            (source / 'added.rs').write_text('new input')
            with self.assertRaisesRegex(ValueError, 'added=.*added.rs'): verify(source, manifest)

    def test_invalid_digest_cache_is_rebuilt_and_links_are_rejected_on_reuse(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'src'
            source.mkdir()
            path = source / 'main.rs'
            path.write_text('source')
            manifest = root / 'manifest.json'
            record(source, manifest)
            cache = source / 'target/xtask/source-digests.json'
            for invalid in ['{truncated', 'null', '{"version":999}', '{"version":1,"source":"wrong","files":{}}']:
                cache.write_text(invalid)
                verify(source, manifest)
                self.assertEqual(json.loads(cache.read_text())['version'], 1)
            tampered = json.loads(cache.read_text())
            tampered['files']['main.rs'][1] = '0' * 64
            cache.write_text(json.dumps(tampered))
            verify(source, manifest)
            self.assertNotEqual(json.loads(cache.read_text())['files']['main.rs'][1], '0' * 64)
            path.unlink()
            path.symlink_to(manifest)
            with self.assertRaisesRegex(ValueError, 'non-regular'): verify(source, manifest)

    def test_working_tree_manifest_preserves_timestamps_and_detects_edits(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'src'
            source.mkdir()
            path = source / 'main.rs'
            path.write_text('first')
            before = path.stat()
            manifest = root / 'manifest.json'
            record(source, manifest)
            self.assertEqual(path.stat().st_mtime_ns, before.st_mtime_ns)
            self.assertEqual(path.stat().st_mode, before.st_mode)
            verify(source, manifest)
            path.write_text('other')
            with self.assertRaises(ValueError):
                verify(source, manifest)
            record(source, manifest)
            path.unlink()
            with self.assertRaises(ValueError):
                verify(source, manifest)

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
            (source / 'kernel' / 'src' / 'target' / 'stale').write_text('excluded cargo output')
            snapshot(source, root / 'one', root / 'one.json')
            (source / 'Cargo.lock').write_text('changed during another invocation')
            snapshot(source, root / 'two', root / 'two.json')
            first = json.loads((root / 'one.json').read_text())['files']
            self.assertEqual(first, {name: hashlib.sha256((root / 'one' / name).read_bytes()).hexdigest()
                                     for name in ['Cargo.lock', '.cargo/config.toml']})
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

    def test_ignored_cache_roots_and_nested_outputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'project'
            source.mkdir()
            for path in ['artifacts/reference', '.cache/download', 'apps/derp/target/debug']:
                cached = source / path
                cached.mkdir(parents=True)
                (cached / 'external').symlink_to('/etc/passwd')
            # Identically named fixtures outside cache roots remain source inputs.
            for path in ['tests/fixtures/artifacts/input', 'tests/fixtures/.cache/input']:
                fixture = source / path
                fixture.parent.mkdir(parents=True, exist_ok=True)
                fixture.write_text('deterministic fixture')
            snapshot(source, root / 'copy', root / 'manifest.json')
            files = json.loads((root / 'manifest.json').read_text())['files']
            self.assertEqual(set(files), {'tests/fixtures/artifacts/input', 'tests/fixtures/.cache/input'})
            verify(root / 'copy', root / 'manifest.json')
            # Verification must reject symlinks in retained fixture inputs too.
            path = root / 'copy/tests/fixtures/artifacts/input'
            path.unlink()
            path.symlink_to('/etc/passwd')
            with self.assertRaises(ValueError): verify(root / 'copy', root / 'manifest.json')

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
