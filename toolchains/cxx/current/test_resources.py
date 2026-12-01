import io
from pathlib import Path
import tarfile
import tempfile
import unittest

import resources as r


class Resources(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def archive(self, entries):
        path = self.root/'source.tar.gz'
        with tarfile.open(path, 'w:gz') as archive:
            for name, data in entries.items():
                info = tarfile.TarInfo('ladybird-commit/'+name)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
        return path, r.digest(path.read_bytes())

    def test_current_paths_and_excluded_sources(self):
        args = self.archive({'LICENSE': b'license', 'Base/res/fonts/test.ttf': b'font',
                             'WebCompat/example.json': b'{}', 'Libraries/code.cpp': b'code'})
        files = r.upstream(*args)
        self.assertEqual(files, {'licenses/ladybird.LICENSE': b'license',
                                'res/fonts/test.ttf': b'font',
                                'res/ladybird/site-compatibility/example.json': b'{}'})
        a = r.write_bundle(files, self.root/'a')
        b = r.write_bundle(dict(reversed(list(files.items()))), self.root/'b')
        self.assertEqual(a, b)
        with tarfile.open(self.root/'a/resources.tar') as archive:
            for member in archive:
                self.assertEqual(member.mtime, 0)
                self.assertEqual(member.mode, 0o644)
                self.assertEqual(archive.extractfile(member).read(), files[member.name])

    def test_derpbird_blocker_resources_and_click_template(self):
        files = r.derpbird_resources(*self.archive({
            'native/Resources/DerpBirdClickToLoad.html': b'click',
            'third_party/ublock-resources/resources/blank.js': b'script',
            'third_party/ublock-resources/LICENSE.txt': b'license',
            'native/Qt/main.cpp': b'source',
        }))
        self.assertEqual(files, {
            'res/ladybird/derpbird/DerpBirdClickToLoad.html': b'click',
            'res/ladybird/templates/derpbird-click-to-load.html': b'click',
            'res/ladybird/ublock-resources/resources/blank.js': b'script',
            'res/ladybird/ublock-resources/LICENSE.txt': b'license',
        })

    def test_tampered_source(self):
        archive, digest = self.archive({'LICENSE': b'license'})
        archive.write_bytes(b'tampered')
        with self.assertRaisesRegex(ValueError, 'digest mismatch'):
            r.upstream(archive, digest)

    def test_fonts_and_license_come_from_archive(self):
        fonts={f'Liberation{family}-{style}.ttf':f'{family}/{style}'.encode()
               for family in ('Mono','Sans','Serif')
               for style in ('Regular','Bold','Italic','BoldItalic')}
        files=r.liberation_fonts(*self.archive(dict(fonts,LICENSE=b'font license')))
        self.assertEqual(files['licenses/Liberation.OFL.txt'],b'font license')
        for name,data in fonts.items():
            self.assertEqual(files['res/fonts/'+name],data)
        with self.assertRaisesRegex(ValueError,'Incomplete'):
            r.liberation_fonts(*self.archive(fonts))

    def test_parent_path_rejected(self):
        args = self.archive({'LICENSE': b'license', 'Base/res/../../escape': b'bad'})
        with self.assertRaisesRegex(ValueError, 'Invalid upstream'):
            r.upstream(*args)

    def test_kernel_size_limit(self):
        with self.assertRaisesRegex(ValueError, '8 MiB'):
            r.write_bundle({'res/large': bytes(r.LIMIT)}, self.root/'large')
        self.assertFalse((self.root/'large').exists())


if __name__ == '__main__':
    unittest.main()
