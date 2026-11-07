import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from host_source import ensure_host_source, OUTPUTS


class HostSourceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.work = Path(self.tmp.name)
        self.archive = self.work / 'mesa.tar.gz'
        with tarfile.open(self.archive, 'w:gz') as tar:
            for name in ('meson.build', 'docs/license.rst'):
                data = b'pinned source\n'
                info = tarfile.TarInfo('mesa-new/' + name)
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
        self.pin = dict(version='new', sha256=hashlib.sha256(self.archive.read_bytes()).hexdigest())

    def old(self):
        for name in OUTPUTS:
            path = self.work/name
            if name.endswith('.json'):
                path.write_text('old result')
            else:
                path.mkdir()
                (path/'evidence').write_text('old evidence')
        (self.work/'host-source/aluminos-source.json').write_text(json.dumps(dict(version='old')))

    def test_upgrade_preserves_evidence_and_invalidates_all_derived_outputs(self):
        self.old()
        source = ensure_host_source(self.work, self.archive, self.pin)
        self.assertEqual(json.loads((source/'aluminos-source.json').read_text()), self.pin)
        previous, = self.work.glob('retired-host-*')
        for name in OUTPUTS:
            self.assertTrue((previous/name).exists())
            if name != 'host-source':
                self.assertFalse((self.work/name).exists())
        self.assertEqual((previous/'host-build/evidence').read_text(), 'old evidence')
        # A second call must reuse the pinned tree, preserving incremental work.
        (self.work/'host-build').mkdir()
        ensure_host_source(self.work, self.archive, self.pin)
        self.assertTrue((self.work/'host-build').is_dir())
        self.assertEqual(len(list(self.work.glob('retired-host-*'))), 1)

    def test_bad_archive_preserves_current_cache(self):
        self.old()
        self.archive.write_bytes(b'corrupt')
        with self.assertRaisesRegex(ValueError, 'SHA256'):
            ensure_host_source(self.work, self.archive, self.pin)
        for name in OUTPUTS:
            self.assertTrue((self.work/name).exists())
        self.assertFalse(list(self.work.glob('retired-host-*')))

    def test_missing_receipt_rebuilds_instead_of_trusting_stale_artifacts(self):
        self.old()
        (self.work/'host-source/aluminos-source.json').unlink()
        ensure_host_source(self.work, self.archive, self.pin)
        self.assertFalse((self.work/'nak-host-build').exists())

if __name__ == '__main__':
    unittest.main()
