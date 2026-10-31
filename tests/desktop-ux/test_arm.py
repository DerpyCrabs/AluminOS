"""ARM provisioning safety controls; no emulator or personal display is used."""
import importlib.util
import os
import re
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch

spec=importlib.util.spec_from_file_location('desktop_ux_arm',Path(__file__).with_name('arm.py'))
arm=importlib.util.module_from_spec(spec);spec.loader.exec_module(arm)

class ArmProvisioning(unittest.TestCase):
    def test_explicit_reserve_candidate_preserves_default_and_rejects_wrong_hash(self):
        with patch.dict(os.environ,{'ALUMINOS_ARM_BROWSER_CANDIDATE':'ambient-unaccepted','ALUMINOS_ARM_TRIAL_STORE':'/ambient'}):
            selected,store=arm.selection()
        self.assertEqual(selected,arm.CANDIDATE)
        self.assertEqual(store,arm.PLATFORM/'target/cxx-trials')
        self.assertEqual(arm.selection(arm.RESERVE_COMMIT_CANDIDATE,Path('/owned/store')),
                         (arm.RESERVE_COMMIT_CANDIDATE,Path('/owned/store')))
        for value in ['', 'missing-hash',arm.RESERVE_COMMIT_CANDIDATE.replace('a809','a808'),
                      arm.RESERVE_COMMIT_CANDIDATE.upper(),
                      'presentationhandoff01@55c3eb4425b5b7a98f0ef921a54b381af95e6fe924480dbffdd8bab1346ea0e4']:
            with self.subTest(value=value),self.assertRaises(ValueError):arm.selection(value,Path('/owned/store'))
        with self.assertRaises(ValueError):arm.selection(arm.RESERVE_COMMIT_CANDIDATE)
        with self.assertRaises(ValueError):arm.selection(arm.RESERVE_COMMIT_CANDIDATE,Path('relative'))
        rust=(arm.ROOT/'xtask/src/desktop_media.rs').read_text()
        for name in ['CANDIDATE','RESERVE_COMMIT_CANDIDATE']:
            self.assertEqual(re.search(r'pub const '+name+r':&str="([^"]+)"',rust)[1],getattr(arm,name))

    def test_wrong_isa_and_descriptor_hash_reject_before_kvm_or_build(self):
        with patch.object(arm.platform,'machine',return_value='x86_64'),patch.object(arm,'sha') as digest:
            with self.assertRaises(RuntimeError):arm.inspect('/assets',candidate=arm.RESERVE_COMMIT_CANDIDATE,trial_store=Path('/owned/store'))
            digest.assert_not_called()
        with patch.object(arm.platform,'machine',return_value='aarch64'),patch.object(arm,'inputs',return_value={'candidate':Path('/descriptor')}),patch.object(arm,'sha',return_value='0'*64),patch.object(arm.os,'open') as kvm:
            with self.assertRaisesRegex(ValueError,'input mismatch: candidate'):
                arm.inspect('/assets',candidate=arm.RESERVE_COMMIT_CANDIDATE,trial_store=Path('/owned/store'))
            kvm.assert_not_called()
        with patch.object(arm,'inspect') as inspect,patch.object(arm,'ignored') as output:
            with self.assertRaises(ValueError):arm.build('/assets','/output',candidate='wrong')
            inspect.assert_not_called();output.assert_not_called()

    def test_actual_build_plan_forwards_explicit_candidate_and_equal_legacy_policy(self):
        for candidate,store in [(arm.CANDIDATE,arm.PLATFORM/'target/cxx-trials'),
                                (arm.RESERVE_COMMIT_CANDIDATE,Path('/owned/immutable-store'))]:
            with tempfile.TemporaryDirectory(dir=arm.ROOT/'target',prefix='arm-candidate-plan-') as directory:
                with patch.dict(os.environ,{'CARGO_HOME':'/owned/cache','ALUMINOS_NATIVE_IDLE_POLICY':'deadline'}),patch.object(arm,'inspect',return_value={}) as inspect,patch.object(arm.subprocess,'run',side_effect=RuntimeError('captured plan')) as child:
                    with self.assertRaisesRegex(RuntimeError,'captured plan'):
                        arm.build('/assets',Path(directory)/'build',candidate=candidate,trial_store=store)
                env=child.call_args.kwargs['env']
                self.assertEqual(env['ALUMINOS_ARM_BROWSER_CANDIDATE'],candidate)
                self.assertEqual(env['ALUMINOS_ARM_TRIAL_STORE'],str(store))
                self.assertEqual(env['ALUMINOS_NATIVE_IDLE_POLICY'],'legacy')
                self.assertEqual(env['ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS'],'0')
                self.assertEqual(env['ALUMINOS_AUDIO_BROWSER_MEMORY'],'8192')
                self.assertEqual(env['CARGO_BUILD_JOBS'],'2')
                self.assertEqual(env['CARGO_HOME'],'/owned/cache')
                inspect.assert_called_once_with('/assets',arm.PLATFORM,candidate,store)

    def test_closed_hardware_uses_kvm_headless_physical_input_and_unix_endpoints(self):
        args=arm.build_command('/owned/runtime','/owned/run','/owned/fat')
        def value(name):return args[args.index(name)+1]
        self.assertEqual(value('-accel'),'kvm');self.assertEqual(value('-cpu'),'host')
        self.assertEqual(value('-m'),'8192M');self.assertEqual(value('-smp'),'1')
        self.assertEqual(value('-display'),'none');self.assertIn('-S',args)
        self.assertIn('virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1920,yres=1080',args)
        self.assertIn('virtio-keyboard-pci,disable-legacy=on,disable-modern=off',args)
        self.assertIn('virtio-tablet-pci,disable-legacy=on,disable-modern=off',args)
        self.assertEqual(value('-qmp'),'unix:/owned/run/qmp.sock,server=on,wait=off')
        self.assertEqual(value('-vnc'),'unix:/owned/run/vnc.sock')
        self.assertIn('if=pflash,format=raw,file=/owned/run/VARS.fd',args)
        self.assertIn('format=raw,readonly=on,file=fat:ro:/owned/fat',args)
        self.assertFalse(any('gtk' in value or 'vfio' in value for value in args))
    def test_invalid_gpu_protocol_extents_are_rejected(self):
        for width,height in [(0,1080),(1920,0),(-1,1080),(1<<32,1080),(1920,1<<32)]:
            with self.subTest(width=width,height=height),self.assertRaises(ValueError):arm.build_command('/runtime','/run','/fat',width,height)
        self.assertIn('virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=4294967295,yres=1',arm.build_command('/runtime','/run','/fat',0xffffffff,1))
    def test_child_environment_cannot_inherit_personal_display_or_loader_injection(self):
        with patch.dict(os.environ,{'DISPLAY':':0','WAYLAND_DISPLAY':'personal','DBUS_SESSION_BUS_ADDRESS':'personal',
                'LD_PRELOAD':'inject.so','LD_AUDIT':'audit.so','LD_LIBRARY_PATH':'/foreign','QEMU_MODULE_DIR':'/foreign'}):
            env=arm.environment(Path('/owned/runtime'))
        for key in ('DISPLAY','WAYLAND_DISPLAY','DBUS_SESSION_BUS_ADDRESS','LD_PRELOAD','LD_AUDIT','QEMU_MODULE_DIR'):self.assertNotIn(key,env)
        self.assertEqual(env['LD_LIBRARY_PATH'],'/owned/runtime')

if __name__=='__main__':unittest.main()
