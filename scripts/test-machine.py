import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
import subprocess
from unittest.mock import patch
spec=importlib.util.spec_from_file_location('machine',Path(__file__).with_name('machine.py'))
m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)

class RemoteJobs(unittest.TestCase):
    def resolve(self,host,jobs):
        remote=Path(__file__).with_name('remote.sh').read_text()
        block=remote.split('if [[ "${7:-4}" == auto ]]; then',1)[1].split('unset ALUMINOS_X86_SMP_NEGATIVE',1)[0]
        script=('hostname() { printf "%s" "$1"; }; nproc() { printf 13; };\n'
                'if [[ "${7:-4}" == auto ]]; then'+block+
                '\nprintf "%s" "$CARGO_BUILD_JOBS"')
        # Substitute only the hostname stub; execute the production admission
        # and worker selection block unchanged with its actual argument slots.
        script=script.replace('printf "%s" "$1"','printf "%s" '+host,1)
        return subprocess.run(['bash','-c',script,'jobs',*['unused']*6,jobs],capture_output=True,text=True)

    def test_mind_uses_available_cpus_and_other_runner_keeps_fixed_limit(self):
        mind=self.resolve('lunarempire','auto')
        self.assertEqual((mind.returncode,mind.stdout),(0,'13'))
        shared=self.resolve('spark','4')
        self.assertEqual((shared.returncode,shared.stdout),(0,'4'))
        rejected=self.resolve('spark','auto')
        self.assertEqual(rejected.returncode,2)
        self.assertIn('requires mind',rejected.stderr)

class Publication(unittest.TestCase):
    def test_stream_archive_update_does_not_repeat_toolchain_bootstrap(self):
        class StopAfterSdk(Exception):pass
        with tempfile.TemporaryDirectory() as temporary,patch.object(m,'ROOT',Path(temporary)):
            root=Path(temporary);(root/'toolchains/cxx').mkdir(parents=True)
            sdk=root/'target/current-sdk'
            files=['bootstrap-runtime.complete','host/compiler','host-browser/tool','link-driver/link',
                   'sysroots/x86_64/usr/include/stdio.h','sysroots/x86_64/usr/lib/libc.a',
                   'build/x86_64-libc/libc.a']
            for name in files:
                p=sdk/name;p.parent.mkdir(parents=True,exist_ok=True);p.write_text('original')
            original_stage=m.stage;calls=[]
            def sdk_only(receipt,inputs,produce,artifacts,**kwargs):
                def bootstrap():calls.append(1);return 'ready'
                original_stage(receipt,inputs,bootstrap,artifacts,**kwargs)
                for name in ('sysroots/x86_64/usr/lib/libc.a','build/x86_64-libc/libc.a'):
                    (sdk/name).write_text('new stream ABI')
                original_stage(receipt,inputs,bootstrap,artifacts,**kwargs)
                self.assertEqual(len(calls),1)
                (sdk/'host/compiler').write_text('replacement compiler')
                original_stage(receipt,inputs,bootstrap,artifacts,**kwargs)
                self.assertEqual(len(calls),2)
                raise StopAfterSdk
            with patch.object(m,'stage',sdk_only),self.assertRaises(StopAfterSdk):m.build()

    def test_complete_generation_replaces_current_and_retains_previous(self):
        with tempfile.TemporaryDirectory() as temporary,patch.object(m,'ROOT',Path(temporary)):
            root=Path(temporary);current=root/'target/system/mind/fat';current.mkdir(parents=True)
            (current/'kernel').write_bytes(b'old')
            for data in (b'new',b'newer'):
                stage=root/'stage';(stage/'fat').mkdir(parents=True)
                (stage/'fat/kernel').write_bytes(data)
                m.write_json(stage/'build.json',dict(files=m.digest_tree(stage/'fat')))
                m.publish(stage)
                self.assertTrue(current.is_symlink());self.assertEqual((current/'kernel').read_bytes(),data)
            self.assertEqual(sorted(p.read_bytes() for p in (root/'target/system/mind/generations').rglob('kernel')),[b'new',b'newer',b'old'])
    def test_identical_image_keeps_current_without_duplicate_generation(self):
        with tempfile.TemporaryDirectory() as temporary,patch.object(m,'ROOT',Path(temporary)):
            root=Path(temporary);current=root/'target/system/mind/fat';current.mkdir(parents=True)
            (current/'kernel').write_bytes(b'same')
            stage=root/'stage';(stage/'fat').mkdir(parents=True)
            (stage/'fat/kernel').write_bytes(b'same')
            receipt=dict(fat='/build/fat',files=m.digest_tree(stage/'fat'))
            m.write_json(stage/'build.json',receipt)
            m.publish(stage)
            self.assertFalse(stage.exists())
            self.assertFalse((current.parent/'generations').exists())
            self.assertEqual((current/'kernel').read_bytes(),b'same')
            self.assertEqual(json.loads((current.parent/'build.json').read_text()),receipt)
    def test_local_build_publication_moves_payload_without_copy(self):
        with tempfile.TemporaryDirectory() as temporary,patch.object(m,'ROOT',Path(temporary)):
            root=Path(temporary);fat=root/'target/system/mind/build/fat';fat.mkdir(parents=True)
            kernel=fat/'kernel';kernel.write_bytes(b'new image')
            inode=kernel.stat().st_ino
            receipt=dict(fat=str(fat),files=m.digest_tree(fat))
            m.publish_build(fat,receipt)
            self.assertFalse(fat.exists())
            published=root/'target/system/mind/fat/kernel'
            self.assertEqual(published.stat().st_ino,inode)
            self.assertEqual(published.read_bytes(),b'new image')

    def test_incomplete_transfer_keeps_current(self):
        with tempfile.TemporaryDirectory() as temporary,patch.object(m,'ROOT',Path(temporary)):
            root=Path(temporary);current=root/'target/system/mind/fat';current.mkdir(parents=True)
            (current/'kernel').write_bytes(b'old')
            stage=root/'stage';(stage/'fat').mkdir(parents=True)
            m.write_json(stage/'build.json',dict(files={'kernel':'missing'}))
            with self.assertRaises(ValueError):m.publish(stage)
            self.assertEqual((current/'kernel').read_bytes(),b'old')

if __name__=='__main__':unittest.main()
