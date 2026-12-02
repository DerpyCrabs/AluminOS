import io
import os
from pathlib import Path
import shutil
import sys
import tarfile
import tempfile
import unittest

from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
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
                             'WebCompat/example.json': b'{}', 'Libraries/code.cpp': b'code',
                             'Base/res/ladybird/about-pages/derpbird.html': b'old entry',
                             'Base/res/ladybird/about-pages/derpbird-assets/obsolete.js': b'old chunk'})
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

    def test_resource_receipt_reuses_and_invalidates_bundle(self):
        source = self.root/'current'
        source.mkdir()
        shutil.copytree(r.HERE/'file-dialog', source/'file-dialog')
        for name in ('resources.py', 'desktop-sources.lock', 'desktop-frame.ts', 'desktop-start.ts',
                     'desktop-resources.patch', 'context-menu.html', 'fonts.conf'):
            shutil.copyfile(r.HERE/name, source/name)
        work = self.root/'prepared'
        work.mkdir()
        for lock, filename in [('source.lock', 'ladybird.tar.gz'),
                               ('dependencies.lock', 'derpbird.tar.gz'),
                               ('data.lock', 'liberation-fonts.tar.gz')]:
            data = filename.encode()
            (work/filename).write_bytes(data)
            (source/lock).write_text(f'{r.digest(data)} {filename} fixture\n')
        style = source/'file-dialog/chooser.css'
        cache = self.root/'cache'

        def generate(work, output):
            return r.write_bundle({'res/chooser.css': style.read_bytes()}, output)

        with patch.object(r, 'HERE', source), patch.object(r, 'build_bun', return_value=Path(sys.executable)), \
                patch.object(r, 'build', side_effect=generate) as build:
            first = r.cached_build(work, self.root/'first', cache)
            (source/'adapter.cpp').write_text('// adapter edit')
            self.assertEqual(first, r.cached_build(work, self.root/'second', cache))
            build.assert_called_once()
            for name in ('resources.tar', 'resources.json'):
                self.assertEqual((self.root/'first'/name).read_bytes(), (self.root/'second'/name).read_bytes())

            style.write_text('body { color: red }')
            changed = r.cached_build(work, self.root/'changed', cache)
            self.assertNotEqual(first['sha256'], changed['sha256'])
            self.assertEqual(build.call_count, 2)
            (cache/'resources.tar').write_bytes(b'corrupt')
            self.assertEqual(changed, r.cached_build(work, self.root/'repaired', cache))
            (cache/'resources.json').unlink()
            self.assertEqual(changed, r.cached_build(work, self.root/'restored', cache))
            self.assertEqual(build.call_count, 4)
            (work/'derpbird.tar.gz').write_bytes(b'tampered')
            with self.assertRaisesRegex(ValueError, 'digest mismatch'):
                r.cached_build(work, self.root/'tampered', cache)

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

    @unittest.skipUnless(os.environ.get('ALUMINOS_RESOURCE_INPUTS'), 'requires pinned source archives')
    def test_pinned_resource_assembly(self):
        manifest = r.build(Path(os.environ['ALUMINOS_RESOURCE_INPUTS']), self.root/'bundle')
        self.assertLessEqual(manifest['bytes'], r.LIMIT)
        with tarfile.open(self.root/'bundle/resources.tar') as archive:
            for entry in ('licenses/DerpUI.txt', 'res/ladybird/desktop/group.html',
                          'res/ladybird/desktop/index.html', 'res/ladybird/about-pages/derpbird.html',
                          'res/ladybird/about-pages/derpbird-chooser.html'):
                self.assertTrue(archive.extractfile(entry).read())
            assets = b''.join(archive.extractfile(member).read() for member in archive
                              if member.name.startswith('res/ladybird/desktop/assets/')
                              and member.name.endswith(('.js', '.css')))
            for excluded in (b'Open backup history', b'NetworkManager tunnels', b'vpn-login',
                             b'vpn-button', b'Time Machine'):
                self.assertNotIn(excluded, assets)

    def test_chrome_entry_and_lazy_chunks(self):
        assets = self.root/'assets'
        assets.mkdir()
        (self.root/'index.html').write_text('<script type="module" src="./assets/index.js"></script>')
        (self.root/'chooser.html').write_text('<script type="module" src="./assets/chooser.js"></script>')
        for name in ('index.js', 'chooser.js', 'worker.js', 'index.js.map'):
            (assets/name).write_bytes(name.encode())
        prefix = 'res/ladybird/about-pages/'
        self.assertEqual(r.chrome_bundle(self.root), {
            prefix+'derpbird.html': b'<script type="module" src="resource://ladybird/about-pages/derpbird-assets/index.js"></script>',
            prefix+'derpbird-chooser.html': b'<script type="module" src="resource://ladybird/about-pages/derpbird-assets/chooser.js"></script>',
            prefix+'derpbird-assets/chooser.js': b'chooser.js',
            prefix+'derpbird-assets/index.js': b'index.js',
            prefix+'derpbird-assets/worker.js': b'worker.js',
        })

    def test_desktop_resource_paths_preserve_both_documents_and_shared_assets(self):
        assets = self.root/'assets'
        assets.mkdir()
        (assets/'panel.js').write_bytes(b'export {}')
        (assets/'theme.css').write_bytes(b'body {}')
        html = (b'<script type="module" src="./assets/panel.js"></script>'
                b'<link rel="stylesheet" href="./assets/theme.css">')
        for name in ('index.html', 'group.html'):
            (self.root/name).write_bytes(html)
        (self.root/'forest.webp').write_bytes(b'wallpaper')
        self.assertEqual(r.desktop_bundle(self.root), {
            'res/ladybird/desktop/index.html': html,
            'res/ladybird/desktop/group.html': html,
            'res/ladybird/desktop/assets/panel.js': b'export {}',
            'res/ladybird/desktop/assets/theme.css': b'body {}',
            'res/ladybird/desktop/forest.webp': b'wallpaper',
        })
        (self.root/'group.html').write_bytes(html.replace(b'panel.js', b'missing.js'))
        with self.assertRaisesRegex(ValueError, 'group.html'):
            r.desktop_bundle(self.root)

    def test_missing_chrome_stylesheet_rejects_bundle(self):
        assets = self.root/'assets'
        assets.mkdir()
        (assets/'index.js').write_text('export {}')
        (self.root/'index.html').write_text(
            '<script type="module" src="./assets/index.js"></script>'
            '<link rel="stylesheet" href="./assets/missing.css">')
        with self.assertRaisesRegex(ValueError, 'index.html references missing asset missing.css'):
            r.chrome_bundle(self.root)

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
        with self.assertRaisesRegex(ValueError, '32 MiB'):
            r.write_bundle({'res/large': bytes(r.LIMIT)}, self.root/'large')
        self.assertFalse((self.root/'large').exists())


if __name__ == '__main__':
    unittest.main()
