import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
import os
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('freeze', Path(__file__).with_name('freeze.py'))
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)


class ClosureTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.records = []
        for name in ('engine.a', 'allocator-bridge.o'):
            p = self.root/name; p.write_bytes(name.encode())
            self.records.append(dict(name=name,source=str(p),sha256=m.sha(p)))
        self.manifest = self.root/'manifest.json'

    def write(self):
        self.manifest.write_text(json.dumps(dict(schema=1,kind='aluminos-current-js-x86_64',inputs=self.records)))
        return m.sha(self.manifest)

    def test_native_filesystem_closure_excludes_browser_resources_and_entries(self):
        records = []
        for name in ('libAluminOSFilesystemProgram.a', 'libsqlite3.a', 'libc++.a', 'libc++abi.a', 'libc.a', 'allocator-bridge.o'):
            path = self.root/name; path.write_bytes(name.encode())
            records.append(dict(name=name, source=str(path), sha256=m.sha(path)))
        data = dict(schema=1, kind='aluminos-native-x86_64', entry='ext4', inputs=records)
        def validate():
            self.manifest.write_text(json.dumps(data))
            return m.validate(self.manifest, m.sha(self.manifest))
        self.assertEqual(validate()['entry'], 'ext4')
        for entry in ('probe', 'browser'):
            data['entry'] = entry
            with self.assertRaises(ValueError): validate()
        data['entry'] = 'ext4'; data['resources'] = {}
        with self.assertRaises(ValueError): validate()
        del data['resources']; data['inputs'] = records[1:]
        with self.assertRaises(ValueError): validate()

    def test_git_entry_requires_its_complete_native_closure(self):
        records=[]
        for name in ('libAluminOSFilesystemProgram.a', 'libAluminOSGit.a', 'libz.a', 'libc++.a', 'libc++abi.a', 'libc.a', 'allocator-bridge.o'):
            path=self.root/name;path.write_bytes(name.encode());records.append(dict(name=name,source=str(path),sha256=m.sha(path)))
        data=dict(schema=1,kind='aluminos-native-x86_64',entry='ext4-git',inputs=records)
        def validate():
            self.manifest.write_text(json.dumps(data));return m.validate(self.manifest,m.sha(self.manifest))
        self.assertEqual(validate()['entry'],'ext4-git')
        data['entry']='ext4'
        with self.assertRaises(ValueError):validate()
        data['entry']='ext4-git';data['inputs']=records[:1]+records[2:]
        with self.assertRaises(ValueError):validate()

    def test_authenticated_inputs(self):
        self.assertEqual(m.validate(self.manifest, self.write())['inputs'], self.records)

    def test_complete_applications_freeze_for_both_architectures_and_presentations(self):
        resource = self.root/'resources.tar'; resource.write_bytes(b'resources')
        for arch in ('x86_64', 'aarch64'):
            for presentation in ('cpu', 'gpu'):
                names = ['libAluminOSCurrentBrowserEntry.a', 'libAluminOSVkQuake.a', 'libSDL3.a']
                if presentation == 'gpu': names.append('libAluminOSCurrentGPU.a')
                names.append('allocator-bridge.o')
                records = []
                for name in names:
                    path = self.root/name; path.write_bytes(name.encode())
                    records.append(dict(name=name, source=str(path), sha256=m.sha(path)))
                data = dict(schema=1, kind=f'aluminos-current-js-{arch}', entry='browser',
                            presentation=presentation, applications=['ladybird', 'vkquake'],
                            inputs=records, resources=dict(source=str(resource), sha256=m.sha(resource)))
                self.manifest.write_text(json.dumps(data))
                output = self.root/f'frozen-{arch}-{presentation}'
                m.freeze(self.manifest, m.sha(self.manifest), output)
                self.assertEqual((output/'current-engine-arch.txt').read_text(), arch+'\n')
                self.assertTrue((output/'libAluminOSVkQuake.a').is_file())
                output.chmod(0o755)

    def test_freeze_reuses_hashes_and_rejects_restored_mtime_source_edits(self):
        output=self.root/'frozen';digest=self.write()
        m.freeze(self.manifest,digest,output)
        with patch('build_stage.hashlib.file_digest',side_effect=AssertionError('unchanged closure rehashed')):
            m.freeze(self.manifest,digest,output)
        source=Path(self.records[0]['source']);before=source.stat()
        source.write_bytes(b'x'*before.st_size)
        os.utime(source,ns=(before.st_atime_ns,before.st_mtime_ns))
        with self.assertRaisesRegex(ValueError,'input digest mismatch'):
            m.freeze(self.manifest,digest,output)
        self.assertFalse(output.with_name(output.name+'.freeze-stage.json').exists())

    def test_freeze_repairs_changed_destination_and_rejects_symlink_substitution(self):
        output=self.root/'frozen';digest=self.write()
        m.freeze(self.manifest,digest,output)
        target=output/self.records[0]['name'];before=target.stat()
        target.chmod(0o644);target.write_bytes(b'x'*before.st_size)
        os.utime(target,ns=(before.st_atime_ns,before.st_mtime_ns))
        m.freeze(self.manifest,digest,output)
        self.assertEqual(target.read_bytes(),Path(self.records[0]['source']).read_bytes())
        output.chmod(0o755)
        moved=output/'moved';target.rename(moved);target.symlink_to(moved)
        with self.assertRaisesRegex(ValueError,'nonregular cached input'):
            m.freeze(self.manifest,digest,output)

    def test_profile_entry_requires_storage_archive_without_ram_resources(self):
        self.write()
        data = json.loads(self.manifest.read_text())
        data['entry'] = 'ext4-profile'
        def validate():
            self.manifest.write_text(json.dumps(data))
            return m.validate(self.manifest, m.sha(self.manifest))
        with self.assertRaisesRegex(ValueError, 'storage entry'): validate()
        data['inputs'][0]['name'] = 'libAluminOSCurrentStorageProbe.a'
        self.assertEqual(validate()['entry'], 'ext4-profile')
        data['resources'] = {}
        with self.assertRaisesRegex(ValueError, 'storage entry'): validate()

    def test_replacement_prunes_retired_inputs_and_preserves_unchanged_files(self):
        output = self.root/'frozen'
        m.freeze(self.manifest, self.write(), output)
        original_time = (output/'allocator-bridge.o').stat().st_mtime_ns
        output.chmod(0o755)
        old = output/'retired-tree'
        old.mkdir()
        (old/'old.a').write_bytes(b'old archive')
        replacement = self.root/'replacement.a'
        replacement.write_bytes(b'current archive')
        self.records[0] = dict(name=replacement.name, source=str(replacement), sha256=m.sha(replacement))
        digest = self.write()
        with self.assertRaises(ValueError): m.freeze(self.manifest, '0'*64, output)
        self.assertTrue((output/'engine.a').exists())
        self.assertTrue(old.exists())
        m.freeze(self.manifest, digest, output)
        self.assertFalse((output/'engine.a').exists())
        self.assertFalse(old.exists())
        self.assertEqual((output/'replacement.a').read_bytes(), replacement.read_bytes())
        self.assertEqual((output/'allocator-bridge.o').stat().st_mtime_ns, original_time)
        times = {p.name:p.stat().st_mtime_ns for p in output.iterdir()}
        m.freeze(self.manifest, digest, output)
        self.assertEqual(times, {p.name:p.stat().st_mtime_ns for p in output.iterdir()})
        output.chmod(0o755)

    def test_manifest_tampering(self):
        digest = self.write()
        self.manifest.write_text(self.manifest.read_text()+' ')
        with self.assertRaisesRegex(ValueError, 'manifest digest'):m.validate(self.manifest,digest)

    def test_archive_tampering(self):
        digest = self.write()
        (self.root/'engine.a').write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError, 'input digest'):m.validate(self.manifest,digest)

    def test_bad_names(self):
        for name in ('../engine.a', 'engine.o', 'allocator-bridge.o', 'dir\\engine.a'):
            with self.subTest(name=name):
                self.records[0]['name'] = name
                with self.assertRaises(ValueError):m.validate(self.manifest,self.write())

    def test_bridge_required(self):
        self.records[-1]['name'] = 'other.o'
        with self.assertRaises(ValueError):m.validate(self.manifest,self.write())

    def test_resource_closure(self):
        self.write()
        resource = self.root/'resources.tar'; resource.write_bytes(b'resources')
        data = json.loads(self.manifest.read_text())
        data['resources'] = dict(source=str(resource), sha256=m.sha(resource))
        self.manifest.write_text(json.dumps(data))
        expected = m.sha(self.manifest)
        frozen = self.root/'frozen'
        m.freeze(self.manifest, expected, frozen)
        self.assertEqual((frozen/'browser-resources.tar').read_bytes(), b'resources')
        frozen.chmod(0o755)
        resource.write_bytes(b'tampered')
        with self.assertRaisesRegex(ValueError, 'resources digest'):
            m.validate(self.manifest, expected)

    def test_resource_free_manifest_removes_prior_bundle(self):
        output = self.root/'frozen'; output.mkdir()
        (output/'browser-resources.tar').write_bytes(b'old resources')
        m.freeze(self.manifest, self.write(), output)
        self.assertFalse((output/'browser-resources.tar').exists())
        output.chmod(0o755)

    def test_browser_entry_binds_both_kernel_and_boot_resource_names(self):
        self.write()
        data=json.loads(self.manifest.read_text())
        data['entry']='browser'
        data['presentation']='cpu'
        data['inputs'][0]['name']='libAluminOSCurrentBrowserEntry.a'
        self.manifest.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError,'archive and resources'):
            m.validate(self.manifest,m.sha(self.manifest))
        resource=self.root/'resources.tar';resource.write_bytes(b'current resources')
        data['resources']=dict(source=str(resource),sha256=m.sha(resource))
        self.manifest.write_text(json.dumps(data))
        output=self.root/'frozen'
        m.freeze(self.manifest,m.sha(self.manifest),output)
        self.assertEqual((output/'current-engine-entry.txt').read_text(),'browser\n')
        self.assertEqual((output/'current-engine-presentation.txt').read_text(),'cpu\n')
        for name in ['resources.tar','browser-resources.tar']:
            self.assertEqual((output/name).read_bytes(),resource.read_bytes())
        output.chmod(0o755)
        m.freeze(self.manifest,self.write(),output)
        self.assertFalse((output/'resources.tar').exists())
        self.assertEqual((output/'current-engine-entry.txt').read_text(),'probe\n')
        self.assertEqual((output/'current-engine-presentation.txt').read_text(),'probe\n')
        output.chmod(0o755)

    def test_unknown_entry_is_rejected(self):
        self.write();data=json.loads(self.manifest.read_text());data['entry']='other'
        self.manifest.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError,'unsupported current engine entry'):
            m.validate(self.manifest,m.sha(self.manifest))

    def test_browser_presentation_requires_matching_archive(self):
        self.write()
        data=json.loads(self.manifest.read_text())
        data['entry']='browser'
        data['inputs'][0]['name']='libAluminOSCurrentBrowserEntry.a'
        resource=self.root/'resources.tar';resource.write_bytes(b'resources')
        data['resources']=dict(source=str(resource),sha256=m.sha(resource))
        def validate():
            self.manifest.write_text(json.dumps(data))
            return m.validate(self.manifest,m.sha(self.manifest))
        with self.assertRaisesRegex(ValueError,'explicit presentation'):validate()
        data['presentation']='gpu'
        with self.assertRaisesRegex(ValueError,'GPU archive mismatch'):validate()
        archive=self.root/'libAluminOSCurrentGPU.a';archive.write_bytes(b'GPU renderer')
        data['inputs'].insert(1,dict(name=archive.name,source=str(archive),sha256=m.sha(archive)))
        self.assertEqual(validate()['presentation'],'gpu')
        output=self.root/'gpu-frozen'
        m.freeze(self.manifest,m.sha(self.manifest),output)
        self.assertEqual((output/'current-engine-presentation.txt').read_text(),'gpu\n')
        output.chmod(0o755)
        data['presentation']='cpu'
        with self.assertRaisesRegex(ValueError,'GPU archive mismatch'):validate()

    def test_browser_package_requires_explicit_build_configuration(self):
        spec=importlib.util.spec_from_file_location('package_engine',Path(__file__).with_name('package-engine.py'))
        package=importlib.util.module_from_spec(spec);spec.loader.exec_module(package)
        cache=self.root/'CMakeCache.txt'
        for text in ('', 'ALUMINOS_CURRENT_DESKTOP:BOOL=MAYBE\n',
                     'ALUMINOS_CURRENT_DESKTOP:BOOL=ON\nALUMINOS_CURRENT_DESKTOP:UNINITIALIZED=OFF\n'):
            cache.write_text(text)
            with self.assertRaisesRegex(ValueError,'desktop configuration'):
                package.desktop_configuration(self.root)
        for value in ('ON','OFF'):
            cache.write_text('ALUMINOS_CURRENT_DESKTOP:BOOL='+value+'\n')
            self.assertEqual(package.desktop_configuration(self.root),value=='ON')


if __name__ == '__main__':unittest.main()
