"""The desktop launcher changes its own environment, never the user's session."""
import importlib.util
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('desktop_launcher',ROOT/'scripts/run-local-desktop.py')
launcher=importlib.util.module_from_spec(spec);spec.loader.exec_module(launcher)

class Launcher(unittest.TestCase):
    def test_native_pixels_do_not_change_the_parent_desktop_environment(self):
        parent={'DISPLAY':':0','WAYLAND_DISPLAY':'wayland-1','GDK_SCALE':'2',
                'GDK_DPI_SCALE':'1.25','LD_PRELOAD':'unrelated','LD_LIBRARY_PATH':'unrelated'}
        child=launcher.desktop_environment(parent)
        self.assertEqual(parent['GDK_SCALE'],'2')
        self.assertEqual(child['DISPLAY'],':0')
        self.assertEqual((child['GDK_SCALE'],child['GDK_DPI_SCALE'],child['GDK_BACKEND']),('1','1','x11'))
        self.assertNotIn('LD_PRELOAD',child);self.assertNotIn('LD_LIBRARY_PATH',child)

    def test_kvm_contract_and_default_existing_server(self):
        fields=dict(line.split('=',1) for line in (ROOT/'board/qemu-q35/local-desktop-launch-contract.txt').read_text().splitlines() if '=' in line)
        self.assertEqual(fields['accelerator'],'kvm')
        self.assertEqual(fields['cpu'],launcher.KVM_CPU)
        self.assertEqual(launcher._gateway.DEFAULT_APP_SERVER,'http://127.0.0.1:3001')

    def test_failed_launch_reaps_only_its_owned_children(self):
        class Child:
            stopped=False
            def poll(self):return 0 if self.stopped else None
            def terminate(self):self.stopped=True
            def wait(self,timeout):return 0
        child=Child()
        def failed(gui,image,server,children,cpus):
            self.assertEqual(cpus,4)
            children.append(child)
            raise RuntimeError('failed admission')
        with patch.object(launcher,'_launch',failed):
            with self.assertRaisesRegex(RuntimeError,'failed admission'):
                launcher.launch(True,'unused','http://127.0.0.1:3001')
        self.assertTrue(child.stopped)

if __name__=='__main__':unittest.main()
