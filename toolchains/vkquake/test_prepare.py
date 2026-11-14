import hashlib
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

from prepare import prepare, reconcile
import subprocess


class SourceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.archive = self.root/'source.tar'
        self.output = self.root/'source'

    def fixture(self, root='vkQuake-abc', escape=False):
        with tarfile.open(self.archive, 'w') as tar:
            for name in ('Quake/main_sdl.c', 'meson.build', 'LICENSE'):
                entry = tarfile.TarInfo(root+'/'+name)
                data = b'fixture\n'
                entry.size = len(data)
                tar.addfile(entry, io.BytesIO(data))
            if escape:
                entry = tarfile.TarInfo(root+'/escape')
                entry.type = tarfile.SYMTYPE
                entry.linkname = '../../outside'
                tar.addfile(entry)
        return dict(revision='abc', sha256=hashlib.sha256(self.archive.read_bytes()).hexdigest())

    def test_preserves_source_and_license(self):
        prepare(self.archive, self.output, self.fixture())
        self.assertEqual((self.output/'LICENSE').read_bytes(), b'fixture\n')
        self.assertTrue((self.output/'aluminos-source.json').is_file())

    def test_bad_digest_does_not_publish_source(self):
        pin = self.fixture()
        pin['sha256'] = '0'*64
        with self.assertRaisesRegex(ValueError, 'SHA256'):
            prepare(self.archive, self.output, pin)
        self.assertFalse(self.output.exists())

    def test_wrong_root_does_not_publish_source(self):
        with self.assertRaisesRegex(ValueError, 'archive root'):
            prepare(self.archive, self.output, self.fixture(root='different'))
        self.assertFalse(self.output.exists())

    def test_escape_does_not_publish_source(self):
        with self.assertRaises(tarfile.FilterError):
            prepare(self.archive, self.output, self.fixture(escape=True))
        self.assertFalse(self.output.exists())

    def test_existing_source_is_not_overwritten(self):
        pin = self.fixture()
        self.output.mkdir()
        (self.output/'keep').write_text('keep')
        with self.assertRaisesRegex(ValueError, 'already exists'):
            prepare(self.archive, self.output, pin)
        self.assertEqual((self.output/'keep').read_text(), 'keep')


class SharedPatchTests(unittest.TestCase):
    def test_overlapping_patches_reconstruct_once_and_preserve_unchanged_mtime(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root/'source'
            (source/'Quake').mkdir(parents=True)
            destination = source/'Quake/shared.c'
            destination.write_text('stale local adaptation\n')
            keep = source/'Quake/native.c'
            keep.write_text('platform adaptation\n')
            archive = root/'source.tar'
            with tarfile.open(archive, 'w') as tar:
                entry = tarfile.TarInfo('vkQuake-abc/Quake/shared.c')
                entry.size = 9
                tar.addfile(entry, io.BytesIO(b'original\n'))
                for name, data in {'meson.build':b'build\n','Quake/main_sdl.c':b'main\n','Quake/native.c':b'platform adaptation\n'}.items():
                    entry=tarfile.TarInfo('vkQuake-abc/'+name);entry.size=len(data)
                    tar.addfile(entry,io.BytesIO(data))
            pin={'revision':'abc','sha256':hashlib.sha256(archive.read_bytes()).hexdigest()}

            patches = []
            for name, before, after in [('benchmark', 'original', 'timed'),
                                        ('lifecycle', 'timed', 'timed and cleaned')]:
                patch = root/(name+'.patch')
                patch.write_text('--- a/Quake/shared.c\n+++ b/Quake/shared.c\n'
                                 '@@ -1 +1 @@\n-'+before+'\n+'+after+'\n')
                patches.append(patch)
            hashes = reconcile(archive, source, pin, patches)
            self.assertEqual(destination.read_text(), 'timed and cleaned\n')
            self.assertEqual(set(hashes), {'benchmark_patch_sha256', 'lifecycle_patch_sha256'})
            before = destination.stat().st_mtime_ns
            self.assertEqual(reconcile(archive, source, pin, patches), hashes)
            self.assertEqual(destination.stat().st_mtime_ns, before)
            self.assertEqual(keep.read_text(), 'platform adaptation\n')
            patches[1].write_text(patches[1].read_text().replace('-timed\n', '-missing\n'))
            with self.assertRaises(subprocess.CalledProcessError):
                reconcile(archive, source, pin, patches)
            self.assertEqual(destination.read_text(), 'timed and cleaned\n')
            self.assertEqual(destination.stat().st_mtime_ns, before)


class ReconcileTests(unittest.TestCase):
    def test_stale_unpatched_instrumentation_is_removed_without_rebuilding_unchanged_files(self):
        from prepare import reconcile
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);archive=root/'source.tar';source=root/'source'
            contents={'meson.build':b'build\n','Quake/main_sdl.c':b'main\n',
                      'Quake/host.c':b'original\n','Quake/common.c':b'clean\n'}
            with tarfile.open(archive,'w') as tar:
                for name,data in contents.items():
                    entry=tarfile.TarInfo('vkQuake-abc/'+name);entry.size=len(data)
                    tar.addfile(entry,io.BytesIO(data))
            pin={'revision':'abc','sha256':hashlib.sha256(archive.read_bytes()).hexdigest()}
            patch=root/'benchmark.patch'
            patch.write_text('--- a/Quake/host.c\n+++ b/Quake/host.c\n@@ -1 +1 @@\n-original\n+measured\n')
            reconcile(archive,source,pin,[patch])
            kept=(source/'Quake/host.c').stat().st_mtime_ns
            (source/'Quake/common.c').write_text('calls removed Host_FilePart\n')
            (source/'obsolete.c').write_text('untracked experiment')
            reconcile(archive,source,pin,[patch])
            self.assertEqual((source/'Quake/common.c').read_bytes(),b'clean\n')
            self.assertFalse((source/'obsolete.c').exists())
            self.assertEqual((source/'Quake/host.c').stat().st_mtime_ns,kept)
            patch.write_text(patch.read_text().replace('-original','-missing'))
            with self.assertRaises(subprocess.CalledProcessError):reconcile(archive,source,pin,[patch])
            self.assertEqual((source/'Quake/host.c').read_bytes(),b'measured\n')


if __name__ == '__main__':
    unittest.main()
