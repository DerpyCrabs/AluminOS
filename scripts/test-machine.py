import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
import subprocess
import os
from unittest.mock import patch
spec=importlib.util.spec_from_file_location('machine',Path(__file__).with_name('machine.py'))
m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)

class MachineConfiguration(unittest.TestCase):
    def setUp(self):
        self.original_probe = m.nvidia_attached
        self.attached = self.enterContext(patch.object(m, 'nvidia_attached', return_value=True))
        self.original_fresh = m.verify_fresh_published_image
        self.fresh = self.enterContext(patch.object(m, 'verify_fresh_published_image', return_value=None))

    def test_run_rejects_stale_published_image(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            src = root / 'kernel/src/main.rs'
            src.parent.mkdir(parents=True)
            src.write_text('fn main() {}\n')
            build_dir = root / 'target/system/spark-3'
            build_dir.mkdir(parents=True)
            digest = m.kernel_source_digest(root, build_dir / 'source-digests.json')
            m.write_json(build_dir / 'build.json', dict(files={}, source_digest=digest))
            self.original_fresh(root, 'spark-3')
            for name in ('ui/scene/src/lib.rs', 'toolchains/mesa/nvk_native_wsi.h'):
                edit = root/name
                edit.parent.mkdir(parents=True)
                edit.write_text('changed')
                with self.assertRaisesRegex(ValueError, 'stale'):
                    self.original_fresh(root, 'spark-3')
                edit.unlink()
            src.write_text('fn main() { /* edited */ }\n')
            with self.assertRaisesRegex(ValueError, 'stale'):
                self.original_fresh(root, 'spark-3')
            m.write_json(build_dir / 'build.json', dict(files={}))
            with self.assertRaisesRegex(ValueError, 'source_digest'):
                self.original_fresh(root, 'spark-3')

    def test_inventory_probe_distinguishes_absence_from_mismatched_pin(self):
        with tempfile.TemporaryDirectory() as work:
            pci = Path(work)
            intel = pci/'0000:00:02.0'
            intel.mkdir()
            (intel/'vendor').write_text('0x8086')
            self.assertFalse(self.original_probe(pci))
            audio = pci/m.NVIDIA_AUDIO
            audio.mkdir()
            self.assertTrue(self.original_probe(pci))
            audio.rmdir()
            other = pci/'0000:03:00.0'
            other.mkdir()
            (other/'vendor').write_text('0x10de')
            (other/'device').write_text('0x2531')
            self.assertTrue(self.original_probe(pci))

    def test_absent_card_uses_virtual_display_only_for_automatic_selection(self):
        from machine_config import configuration
        self.attached.return_value = False
        config = configuration('mind')
        with patch.dict(os.environ, {'ALUMINOS_VFIO_ESP':'/runner/system/esp'}, clear=True), patch('system_vm.run') as virtual, patch.object(m.subprocess, 'run') as physical:
            m.run_system(config, 'browser', 45)
            virtual.assert_called_once()
            physical.assert_not_called()
            m.run_system(config, 'browser', 45, gpu='nvidia')
            physical.assert_called_once()

    def test_intel_selection_survives_sudo_and_rejects_unqualified_workflows(self):
        from machine_config import configuration
        with patch.dict(os.environ,{'ALUMINOS_INTEL_GPU':'1'},clear=True),patch.object(m.subprocess,'run') as launch:
            m.run_system(configuration('mind'),'browser',30)
            argv=launch.call_args.args[0]
            self.assertEqual(argv[:3],['sudo','-n','env'])
            self.assertLess(argv.index('ALUMINOS_INTEL_GPU=1'),argv.index('systemd-inhibit'))
            launch.reset_mock()
            with self.assertRaises(ValueError):m.run_system(configuration('spark-3'),'browser',30)
            launch.assert_not_called()
            m.run_system(configuration('mind'),'vkquake',30)
            command=launch.call_args.args[0]
            self.assertIn('--game-assets',command)
            self.assertIn('ALUMINOS_INTEL_GPU=1',command)

    def test_interactive_intel_preserves_only_requested_vm_options(self):
        from machine_config import configuration
        options = dict(ALUMINOS_INTEL_GPU='1', ALUMINOS_VM_INTERACTIVE='offline',
                       ALUMINOS_VM_MEMORY_MIB='24576')
        with patch.dict(os.environ, options, clear=True), patch.object(os, 'geteuid', return_value=1000), patch.object(m.subprocess, 'run') as launch:
            for peer in (None, '192.0.2.1:1234'):
                with self.assertRaises(ValueError):
                    m.run_system(configuration('thinkpad'), 'browser', 90, gpu='intel', journal_peer=peer)
            launch.assert_not_called()
            m.run_system(configuration('thinkpad'), 'browser', 90, gpu='intel', journal_peer='127.0.0.1:1234')
            command = launch.call_args.args[0]
            self.assertEqual(command[command.index('--gpu')+1], 'intel')
            for name, value in options.items():
                self.assertIn(f'{name}={value}', command)

    def test_intel_offscreen_is_an_explicit_runtime_application(self):
        from machine_config import configuration
        with patch.dict(os.environ,{'ALUMINOS_INTEL_GPU':'1'},clear=True),patch.object(m.subprocess,'run') as launch:
            m.run_system(configuration('mind'),'intel-offscreen',30)
            self.assertIn('--intel-offscreen',launch.call_args.args[0])
            self.assertNotIn('--browser',launch.call_args.args[0])
        with patch.dict(os.environ,{},clear=True),patch.object(m.subprocess,'run') as launch:
            with self.assertRaises(ValueError):m.run_system(configuration('mind'),'intel-offscreen',30)
            launch.assert_not_called()

    def test_remote_intel_runtime_selector_reaches_timeout_admission_without_launch(self):
        script=Path(__file__).with_name('remote.sh')
        result=subprocess.run(['bash',str(script),'run','--machine','mind','--gpu','intel',
                               '--case','intel-offscreen','--timeout','301'],capture_output=True,text=True)
        self.assertEqual(result.returncode,2)
        self.assertNotIn('Invalid image case',result.stderr)
        self.assertIn('300',result.stderr)

    def test_usb_pointer_selection_survives_privileged_runner(self):
        from machine_config import configuration
        for pointer in ['mouse','tablet','wacom']:
            with patch.dict(os.environ,{'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_POINTER':pointer,'ALUMINOS_USB_HUBS':'2'},clear=True),patch.object(m.subprocess,'run') as launch:
                m.run_system(configuration('mind'),'browser',45)
                argv=launch.call_args.args[0]
                self.assertEqual(argv[:3],['sudo','-n','env'])
                self.assertIn('ALUMINOS_USB_POINTER='+pointer,argv)
                self.assertIn('ALUMINOS_USB_INPUT=1',argv)
                self.assertIn('ALUMINOS_USB_HUBS=2',argv)

    def test_nvme_selection_survives_sudo_with_and_without_usb(self):
        from machine_config import configuration
        for usb in ('0','1'):
            for mode in ('0','1','write','fault','write-fault','flush-fault','cancel','timeout'):
                with self.subTest(usb=usb,mode=mode),patch.dict(os.environ,{'ALUMINOS_NVME':mode,'ALUMINOS_USB_INPUT':usb},clear=True),patch.object(m.subprocess,'run') as launch:
                    m.run_system(configuration('mind'),'browser',45)
                    argv=launch.call_args.args[0]
                    self.assertEqual(argv[:3],['sudo','-n','env'])
                    self.assertEqual(argv.count('env'),1)
                    self.assertEqual(argv[3],'ALUMINOS_NVME='+mode)
                    self.assertLess(argv.index('ALUMINOS_NVME='+mode),argv.index('systemd-inhibit'))
        with patch.dict(os.environ,{'ALUMINOS_NVME':'invalid'},clear=True),patch.object(m.subprocess,'run') as launch:
            with self.assertRaises(ValueError):m.run_system(configuration('mind'),'browser',45)
            launch.assert_not_called()

    def test_display_releases_input_only_after_validated_screendump(self):
        import runtime_diagnostics as diagnostics
        from unittest.mock import Mock
        import time

        with tempfile.TemporaryDirectory() as work:
            runner = Mock()
            directory = Path(work)
            read = lambda: 'AluminOS: GPU panels fenced=complete'
            with patch.object(diagnostics.subprocess, 'run', side_effect=ValueError('bad pixels')):
                with self.assertRaisesRegex(ValueError, 'bad pixels'):
                    diagnostics.exercise_display(runner, 'display', read, time.monotonic()+2, directory)
            self.assertEqual([call.args[0] for call in runner.call.call_args_list], ['screendump'])
            runner.reset_mock()
            with patch.object(diagnostics.subprocess, 'run') as check:
                diagnostics.exercise_display(runner, 'display', read, time.monotonic()+2, directory)
            check.assert_called_once()
            self.assertEqual([call.args[0] for call in runner.call.call_args_list], ['screendump', 'input-send-event'])
            self.assertEqual([event['data']['down'] for event in runner.call.call_args.args[1]['events']], [True,False])

    def test_virtual_run_uses_shared_published_system(self):
        from machine_config import configuration
        with patch('system_vm.run') as run_virtual, patch.object(m.subprocess, 'run') as physical:
            config = configuration('spark-3')
            m.run_system(config, 'browser', 45)
            run_virtual.assert_called_once_with(m.ROOT, config, 'browser', 45, None, usb_image=False, stress_seed=None)
            physical.assert_not_called()

    def test_physical_run_preserves_device_contract_and_runtime_selection(self):
        from machine_config import configuration
        with patch.dict(os.environ, {}, clear=True), patch.object(m, 'MACHINE', 'mind'), patch.object(m.subprocess, 'run') as launch:
            m.run_system(configuration('mind'), 'browser', 45)
            argv = launch.call_args.args[0]
            self.assertIn('--browser', argv)
            self.assertEqual(argv[argv.index('--esp')+1], str(m.ROOT/'target/system/mind/fat'))
            self.assertEqual(argv[argv.index('--seconds')+1], '45')
            m.run_system(configuration('mind'), 'vkquake', 60)
            argv = launch.call_args.args[0]
            self.assertNotIn('--browser', argv)
            self.assertIn('--game-assets', argv)

    def test_architecture_and_graphics_are_inventory_data(self):
        from machine_config import configuration
        self.assertEqual(configuration('mind')['arch'], 'x86_64')
        self.assertEqual(configuration('mind')['graphics'], 'nvidia')
        for name in ('spark-1', 'spark-2', 'spark-3'):
            self.assertEqual(configuration(name)['arch'], 'aarch64')
            self.assertEqual(configuration(name)['graphics'], 'virtio')
        with self.assertRaises(ValueError): configuration('../mind')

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
            with patch.dict('sys.modules', {'system_vm': None}),patch.object(m,'stage',sdk_only),self.assertRaises(StopAfterSdk):m.build()

    def test_complete_generation_replaces_current_and_retains_previous(self):
        with tempfile.TemporaryDirectory() as temporary,patch.object(m,'ROOT',Path(temporary)):
            root=Path(temporary);current=root/f'target/system/{m.MACHINE}/fat';current.mkdir(parents=True)
            (current/'kernel').write_bytes(b'old')
            for data in (b'new',b'newer'):
                stage=root/'stage';(stage/'fat').mkdir(parents=True)
                (stage/'fat/kernel').write_bytes(data)
                m.write_json(stage/'build.json',dict(files=m.digest_tree(stage/'fat')))
                m.publish(stage)
                self.assertTrue(current.is_symlink());self.assertEqual((current/'kernel').read_bytes(),data)
            self.assertEqual(sorted(p.read_bytes() for p in (root/f'target/system/{m.MACHINE}/generations').rglob('kernel')),[b'new',b'newer',b'old'])
    def test_identical_image_keeps_current_without_duplicate_generation(self):
        with tempfile.TemporaryDirectory() as temporary,patch.object(m,'ROOT',Path(temporary)):
            root=Path(temporary);current=root/f'target/system/{m.MACHINE}/fat';current.mkdir(parents=True)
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
            root=Path(temporary);fat=root/f'target/system/{m.MACHINE}/build/fat';fat.mkdir(parents=True)
            kernel=fat/'kernel';kernel.write_bytes(b'new image')
            inode=kernel.stat().st_ino
            receipt=dict(fat=str(fat),files=m.digest_tree(fat))
            m.publish_build(fat,receipt)
            self.assertFalse(fat.exists())
            published=root/f'target/system/{m.MACHINE}/fat/kernel'
            self.assertEqual(published.stat().st_ino,inode)
            self.assertEqual(published.read_bytes(),b'new image')

    def test_incomplete_transfer_keeps_current(self):
        with tempfile.TemporaryDirectory() as temporary,patch.object(m,'ROOT',Path(temporary)):
            root=Path(temporary);current=root/f'target/system/{m.MACHINE}/fat';current.mkdir(parents=True)
            (current/'kernel').write_bytes(b'old')
            stage=root/'stage';(stage/'fat').mkdir(parents=True)
            m.write_json(stage/'build.json',dict(files={'kernel':'missing'}))
            with self.assertRaises(ValueError):m.publish(stage)
            self.assertEqual((current/'kernel').read_bytes(),b'old')

if __name__=='__main__':unittest.main()
