"""ARM provisioning safety controls; no emulator or personal display is used."""
import importlib.util
import os
from pathlib import Path
import unittest
from unittest.mock import patch

spec=importlib.util.spec_from_file_location('desktop_ux_arm',Path(__file__).with_name('arm.py'))
arm=importlib.util.module_from_spec(spec);spec.loader.exec_module(arm)

class ArmProvisioning(unittest.TestCase):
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
