import importlib.util
from pathlib import Path
import unittest
import subprocess
import json
import tempfile
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('vfio', Path(__file__).with_name('vfio-gpu.py'))
v = importlib.util.module_from_spec(spec)
spec.loader.exec_module(v)


class AssignmentTests(unittest.TestCase):
    def test_retained_requires_post_prepare_presentations_and_source_release(self):
        line='AluminOS: NVIDIA retained mode=1920x1280 frames=2 source-release=verified lifetime=after-prepare'
        good=line+'\nAluminOS: TEST PASS\n'
        v.validate_retained_result(33,good)
        for code,text in [(35,good),(33,'AluminOS: TEST PASS'),(33,good+line),
                          (33,good+'AluminOS: TEST FAIL'),
                          (33,good.replace('frames=2','frames=1')),
                          (33,good.replace('1920x1280','0x1280')),
                          (33,good.replace('verified lifetime','pending lifetime'))]:
            with self.subTest(code=code,text=text),self.assertRaises(RuntimeError):
                v.validate_retained_result(code,text)

    def test_scanout_requires_two_ordered_presentations_and_disable(self):
        window = 'AluminOS: NVIDIA window id=0x800 window=3'
        line = 'AluminOS: NVIDIA scanout id=0x800 window=3 buffers=2 upload=verified timestamps=100,200,300 presentation=non-tearing notifier=begun disabled=verified'
        v.validate_display_presentations([window, line])
        v.validate_display_presentations([])
        for lines in [[window], [window, line, line], [line],
                      [window, line.replace('window=3', 'window=2')],
                      [window, line.replace('100,200,300', '100,100,300')],
                      [window, line.replace('non-tearing', 'tearing')],
                      [window, line.replace('disabled=verified', 'disabled=false')]]:
            with self.assertRaises(RuntimeError):
                v.validate_display_presentations(lines)

    def test_display_mode_check_matches_full_configuration(self):
        line = 'AluminOS: NVIDIA mode-check heads=2 windows=2 possible=verified min-vpstate=0 min-pstate=8'
        v.validate_display_mode_check([line], 2)
        for lines, count in [([], 2), ([line, line], 2), ([line], 1),
                             ([line.replace('windows=2', 'windows=1')], 2),
                             ([line.replace('verified', 'false')], 2),
                             ([line.replace('min-vpstate=0', 'min-vpstate=4294967296')], 2)]:
            with self.assertRaises(RuntimeError):
                v.validate_display_mode_check(lines, count)

    def test_firmware_preparer_rejects_unpinned_extractor_before_execution(self):
        path = Path(__file__).with_name('prepare-nvidia-firmware.py')
        spec = importlib.util.spec_from_file_location('prepare_nvidia', path)
        prepare = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(prepare)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/'nouveau').mkdir()
            (root/'nouveau/extract-firmware-nouveau.py').write_text('raise Exception("executed")')
            with self.assertRaisesRegex(ValueError, 'pinned NVIDIA'):
                prepare.prepare(root, root/'package', root/'work')
            self.assertFalse((root/'work').exists())

    def test_dma_environment_requires_translated_group_and_safe_interrupts(self):
        good = {'group_type': 'DMA', 'unsafe_interrupts': 'N', 'noiommu': 'disabled', 'iommu': '/sys/devices/virtual/iommu/dmar1'}
        v.validate_dma_environment(good)
        for key, value in [('group_type', 'identity'), ('group_type', 'blocked'),
                           ('unsafe_interrupts', 'Y'), ('noiommu', 'enabled'), ('noiommu', 'unknown'), ('iommu', '')]:
            with self.subTest(key=key, value=value), self.assertRaises(RuntimeError):
                v.validate_dma_environment(dict(good, **{key: value}))

    def test_native_result_requires_guest_inventory_and_normal_exit(self):
        lines = ['AluminOS: LAUNCH contract=verified',
                'AluminOS: NVIDIA GSP init-status=0 static-bytes=896 hs-executions=1 suspend=verified unload=verified',
                 'AluminOS: NVIDIA inventory=verified reset=flr mmio=ga106 windows=verified native-dma=falcon-256b-verified firmware=booter-upload-verified vbios=fwsec-located fwsec=frts-verified gsp=init-unload-verified',
                 'AluminOS: NVIDIA CE bytes=65536 ram-vram-ram=verified fence=a2000001 input=unchanged guard=verified pramin=copy-verified',
                'AluminOS: NVIDIA MSI source=gpu-leaf-trigger delivered=2 masked=verified ack-rearm=verified disabled=verified',
                 'AluminOS: TEST PASS']
        lines.insert(1, 'AluminOS: NVIDIA RM objects=19 alloc-free=verified invalid-class=22 gpu-vm=copy-translation-verified pramin=64k-two-patterns vram-offset=0x172da0000 vram-bytes=131072')
        lines.insert(2, 'AluminOS: NVIDIA channel=alloc-free-verified class=c56f ce=c7b5 engine=copy2 schedule=enable-submit-disable token=0x10001 method-bytes=20480')
        lines.append('AluminOS: NVIDIA CE IRQ source=gsp-table vector=7 delivered=1 acknowledged=verified')
        lines.append('AluminOS: NVIDIA recovery fault=unmapped-input va=0x300000 mmu-events=1 fence-timeout=verified polls=10000000 elapsed-ns=1000 buffers=unchanged vram=unchanged channel=recreated retry=copy-fence-irq-verified')
        lines.append('AluminOS: NVIDIA displays supported=0xff00 connected=0x0')
        lines.append('AluminOS: NVIDIA display-core class=c67d memory=owned-coherent-ram bytes=4096 commands=100 get=100 updates=2 notifier=finished guards=unchanged alloc-free=verified')
        lines.append('AluminOS: NVIDIA mode-check heads=0 windows=0 possible=verified min-vpstate=0 min-pstate=0')
        lines.append('AluminOS: NVIDIA display-engine class=c670 core-class=c67d heads=4 common-caps=0x2f engine-caps=0x24 alloc-free=verified')
        serial = '\n'.join(lines)
        v.validate_native_result(33, serial)
        for code, text in [(0, serial), (35, serial), (None, serial),
                           (33, '\n'.join(lines[1:])), (33, '\n'.join(lines[::2])),
                           (33, serial.replace('init-status=0', 'init-status=64')),
                           (33, serial.replace('commands=100 get=100', 'commands=100 get=0')),
                           (33, serial.replace('updates=2', 'updates=1')),
                           (33, serial.replace('notifier=finished', 'notifier=begun')),
                           (33, serial.replace('guards=unchanged', 'guards=corrupted')),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA display-core '))),
                           (33, serial+'\n'+next(line for line in lines if line.startswith('AluminOS: NVIDIA display-core '))),
                           (33, serial.replace('hs-executions=1', 'hs-executions=0')),
                           (33, serial.replace('invalid-class=22', 'invalid-class=0')),
                           (33, serial.replace('class=c56f ce=c7b5', 'class=c56f ce=c6b5')),
                           (33, serial.replace('enable-submit-disable', 'not-scheduled')),
                           (33, serial.replace('fence=a2000001', 'fence=0')),
                           (33, serial.replace('delivered=2', 'delivered=0')),
                           (33, serial.replace('vector=7', 'vector=256')),
                           (33, serial.replace('mmu-events=1', 'mmu-events=0')),
                           (33, serial.replace('polls=10000000', 'polls=0')),
                           (33, serial.replace('polls=10000000', 'polls=10000001')),
                           (33, serial.replace('polls=10000000', 'polls=1')),
                           (33, serial.replace('buffers=unchanged', 'buffers=corrupted')),
                           (33, serial.replace('vram=unchanged', 'vram=corrupted')),
                           (33, serial.replace('channel=recreated', 'channel=not-recreated')),
                           (33, serial.replace('retry=copy-fence-irq-verified', 'retry=not-tested')),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA recovery '))),
                           (33, serial.replace('delivered=1', 'delivered=0')),
                           (33, serial.replace('acknowledged=verified', 'acknowledged=not-tested')),
                           (33, serial+'\n'+lines[-1]),
                           (33, serial+'\n'+next(line for line in lines if line.startswith('AluminOS: NVIDIA recovery '))),
                           (33, serial+'\n'+next(line for line in lines if line.startswith('AluminOS: NVIDIA CE IRQ '))),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA CE IRQ '))),
                           (33, serial.replace('masked=verified', 'masked=not-tested')),
                           (33, serial.replace('ack-rearm=verified', 'ack-rearm=not-tested')),
                           (33, serial.replace('disabled=verified', 'disabled=not-tested')),
                           (33, serial+'\n'+'AluminOS: NVIDIA MSI source=gpu-leaf-trigger delivered=2 masked=verified ack-rearm=verified disabled=verified'),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA MSI '))),
                           (33, serial.replace('input=unchanged', 'input=corrupted')),
                           (33, serial.replace('guard=verified', 'guard=corrupted')),
                           (33, serial.replace('pramin=copy-verified', 'pramin=not-tested')),
                           (33, serial.replace('method-bytes=20480', 'method-bytes=0')),
                           (33, serial.replace('method-bytes=20480', 'method-bytes=1048577')),
                           (33, serial+'\n'+lines[2]),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA channel='))),
                           (33, serial.replace('gpu-vm=copy-translation-verified', 'gpu-vm=not-bound')),
                           (33, serial.replace('vram-bytes=131072', 'vram-bytes=4096')),
                           (33, serial.replace('0x172da0000', '0x172da0001')),
                           (33, serial+'\nAluminOS: TEST FAIL'),
                           (33, serial+'\nAluminOS: TEST PASS')]:
            with self.subTest(code=code, text=text), self.assertRaises(RuntimeError):
                v.validate_native_result(code, text)

    def test_display_inventory_requires_unique_edid_for_each_connected_display(self):
        inventory = 'AluminOS: NVIDIA displays supported=0xff00 connected=0x200'
        monitor = ('AluminOS: NVIDIA monitor id=0x200 edid-bytes=256 checksum=verified digital=true '
                   'detailed-modes=2 preferred=1280x720 pixel-clock=74250000 refresh-millihz=60000')
        output = ('AluminOS: NVIDIA output id=0x200 signal=Tmds resource=2:4294967295 '
                  'protocol=1 dcb=3 clock-limit=165000000 dongle-flags=0x13 dongle-clock=165000000')
        v.validate_display_inventory([inventory, monitor, output])
        for bad in [output.replace('id=0x200', 'id=0x400'),
                    output.replace('clock-limit=165000000', 'clock-limit=165000001'),
                    output.replace('clock-limit=165000000', 'clock-limit=0'),
                    output.replace('signal=Tmds', 'signal=DisplayPort'),
                    output.replace('dongle-flags=0x13', 'dongle-flags=0x23'),
                    output.replace('resource=2:4294967295', 'resource=2:4294967296')]:
            with self.subTest(output=bad), self.assertRaises(RuntimeError):
                v.validate_display_inventory([inventory, monitor, bad])
        with self.assertRaises(RuntimeError):
            v.validate_display_inventory([inventory, monitor, output, output])
        with self.assertRaises(RuntimeError):
            v.validate_display_inventory([inventory, monitor])
        v.validate_display_inventory(['AluminOS: NVIDIA displays supported=0xff00 connected=0x0'])
        for lines in [[inventory], [inventory, monitor, monitor], [inventory, inventory, monitor],
                      [inventory.replace('connected=0x200', 'connected=0x1'), monitor],
                      [inventory, monitor.replace('id=0x200', 'id=0x300')],
                      [inventory, monitor.replace('edid-bytes=256', 'edid-bytes=255')],
                      [inventory, monitor.replace('edid-bytes=256', 'edid-bytes=2176')],
                      [inventory, monitor.replace('checksum=verified', 'checksum=bad')],
                      [inventory, monitor.replace('detailed-modes=2', 'detailed-modes=95')],
                      [inventory, monitor.replace('pixel-clock=74250000', 'pixel-clock=0')]]:
            with self.subTest(lines=lines), self.assertRaises(RuntimeError):
                v.validate_display_inventory([*lines, output])

    def test_display_engine_requires_unique_complete_routes(self):
        engine = 'AluminOS: NVIDIA display-engine class=c670 core-class=c67d heads=2 common-caps=0x8 engine-caps=0x0 alloc-free=verified'
        inventory = 'AluminOS: NVIDIA displays supported=0xff00 connected=0x600'
        a = 'AluminOS: NVIDIA route id=0x200 sor=3 assignment=readback-verified'
        b = 'AluminOS: NVIDIA route id=0x400 sor=1 assignment=readback-verified'
        v.validate_display_engine([engine, inventory, a, b])
        for lines in [[inventory, a, b], [engine, engine, inventory, a, b],
                      [engine, inventory, a], [engine, inventory, a, a, b],
                      [engine, inventory, a, b.replace('sor=1', 'sor=3')],
                      [engine, inventory, a, b.replace('sor=1', 'sor=4')],
                      [engine, inventory, a, b.replace('id=0x400', 'id=0x800')],
                      [engine.replace('heads=2', 'heads=0'), inventory, a, b],
                      [engine.replace('heads=2', 'heads=9'), inventory, a, b],
                      [engine.replace('common-caps=0x8', 'common-caps=0x100'), inventory, a, b]]:
            with self.subTest(lines=lines), self.assertRaises(RuntimeError):
                v.validate_display_engine(lines)

    def test_staged_raster_requires_output_limit_and_unique_head(self):
        base = ['AluminOS: NVIDIA display-engine class=c670 core-class=c67d heads=2 common-caps=0x8 engine-caps=0x0 alloc-free=verified',
                'AluminOS: NVIDIA output id=0x800 signal=Tmds resource=2:0 protocol=1 dcb=2 clock-limit=165000000 dongle-flags=0x13 dongle-clock=165000000']
        raster = 'AluminOS: NVIDIA raster id=0x800 head=1 mode=1280x720 clock=74250000 refresh-millihz=60000 pipeline=rgb-direct assembly=readback-verified active=false'
        v.validate_display_rasters(base+[raster])
        for bad in [raster.replace('head=1', 'head=2'), raster.replace('id=0x800', 'id=0x400'),
                    raster.replace('clock=74250000', 'clock=165000001'), raster.replace('mode=1280', 'mode=0'),
                    raster.replace('active=false', 'active=true')]:
            with self.subTest(raster=bad), self.assertRaises(RuntimeError):
                v.validate_display_rasters(base+[bad])
        for extra in [[], [raster, raster]]:
            with self.assertRaises(RuntimeError):
                v.validate_display_rasters(base+extra)

    def test_scanout_surface_matches_raster_and_owned_extent(self):
        raster = 'AluminOS: NVIDIA raster id=0x800 head=1 mode=257x129 clock=10000000 refresh-millihz=60000 pipeline=rgb-direct assembly=readback-verified active=false'
        window = 'AluminOS: NVIDIA window id=0x800 window=3 size=257x129 pitch=1088 bytes=143360 format=argb8888 memory=owned-vram pipeline=rgb-direct assembly=readback-verified active=false'
        self.assertEqual(v.validate_display_windows([raster, window]), 1)
        self.assertEqual(v.validate_display_windows([]), 0)
        for bad in [window.replace('pitch=1088', 'pitch=1028'), window.replace('bytes=143360', 'bytes=139264'),
                    window.replace('window=3', 'window=32'), window.replace('id=0x800', 'id=0x400'),
                    window.replace('size=257x129', 'size=256x129')]:
            with self.subTest(window=bad), self.assertRaises(RuntimeError):
                v.validate_display_windows([raster, bad])
        with self.assertRaises(RuntimeError):
            v.validate_display_windows([raster, window, window])
        with self.assertRaises(RuntimeError):
            v.validate_display_windows([raster])

    def test_native_probe_rejects_other_boot_contract_before_artifact_access(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp)
            (esp/'launch-contract').write_text('AluminOS trusted launch v2\npassthrough=none\n')
            with self.assertRaisesRegex(RuntimeError, 'exact NVIDIA launch contract'):
                v.validate_native_esp(esp, Path(__file__).resolve().parents[1])

    def test_native_probe_rejects_extra_boot_modules(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp)
            root = Path(__file__).resolve().parents[1]
            (esp/'launch-contract').write_bytes((root/'board/qemu-q35/nvidia-launch-contract.txt').read_bytes())
            (esp/'limine.conf').write_text('module_path: boot():/unreviewed\n')
            with self.assertRaisesRegex(RuntimeError, 'boot configuration'):
                v.validate_native_esp(esp, root)

    def test_group_rejects_unrelated_endpoint(self):
        members = {v.GPU: '0x030000', v.AUDIO: '0x040300', '0000:03:01.0': '0x060400'}
        v.validate_members(members)
        with self.assertRaises(RuntimeError):
            v.validate_members(dict(members, **{'0000:05:00.0': '0x010802'}))
        with self.assertRaises(RuntimeError):
            v.validate_members({v.GPU: '0x030000'})

    def test_qmp_nested_bridge_inventory(self):
        self.assertEqual(v.pci_ids([{'devices': [{'pci_bridge': {'devices': [
            {'id': {'vendor': 0x10de, 'device': 0x2531}},
            {'id': {'vendor': 0x10de, 'device': 0x228e}}]}}]}]),
            {(0x10de, 0x2531), (0x10de, 0x228e)})

    def test_reserved_mode_rejects_host_drivers(self):
        with self.assertRaises(RuntimeError):
            v.require_reserved({'drivers': {v.GPU: 'nouveau', v.AUDIO: 'snd_hda_intel'}})
        with self.assertRaises(RuntimeError):
            v.require_reserved({'drivers': {v.GPU: 'vfio-pci', v.AUDIO: 'snd_hda_intel'}})
        v.require_reserved({'drivers': {v.GPU: 'vfio-pci', v.AUDIO: 'vfio-pci'}})

    def test_remote_rejects_unsupported_modes_before_ssh(self):
        script = str(Path(__file__).with_name('remote.sh'))
        for args in [[], ['--target', 'aarch64'],
                     ['--target', 'x86_64', '--case', 'pass'],
                     ['--target', 'x86_64', '--timeout', '301'],
                     ['--target', 'x86_64', '--timeout', 'bad']]:
            result = subprocess.run(['bash', script, 'vfio', *args], capture_output=True)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertNotIn(b'Runner:', result.stdout)

    def test_failed_cycle_retains_failure_outcome(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(v, 'vm', side_effect=RuntimeError('QMP timeout')):
            directory = Path(tmp)/'cycle'
            with self.assertRaisesRegex(RuntimeError, 'QMP timeout'):
                v.run_cycle(directory, 1)
            outcome = json.loads((directory/'outcome.json').read_text())
            self.assertFalse(outcome['success'])
            self.assertEqual(outcome['error'], 'QMP timeout')

    def test_cycle_rejects_loss_of_vfio_ownership(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(v, 'vm'), \
                patch.object(v, 'preflight', return_value={'drivers': {v.GPU: 'nouveau'}}):
            directory = Path(tmp)/'cycle'
            with self.assertRaises(RuntimeError):
                v.run_cycle(directory, 1)
            self.assertFalse(json.loads((directory/'outcome.json').read_text())['success'])

    def test_default_remote_commands_do_not_capture_gpu(self):
        text = Path(__file__).with_name('remote.sh').read_text()
        self.assertIn('if [[ "$2" == vfio || "$2" == vfio-setup ]]; then', text)
        self.assertNotIn('vfio-pci', Path(__file__).parents[1].joinpath('xtask/src/lib.rs').read_text())


if __name__ == '__main__':
    unittest.main()
