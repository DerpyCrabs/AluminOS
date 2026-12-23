"""Host checks for Linux VFIO admission and separate acceptance criteria."""
import argparse
import importlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image

import run


RENDER = ('A2000: INFO NVIDIA RTX A2000 GA106 vram=6150553600 bar1=268435456\n'
          'A2000: GEM requested=4097 size=8192 closed=ENOENT\n'
          'A2000: PTIMER PASS delta=9696\n'
          'A2000: GEM_MAP PASS shared=2 foreign=ENOENT closed=ENOENT\n'
          'A2000: TOPOLOGY PASS SM=86 SMs=26 GPCs=3 TPCs=13 warps=48 NVDEC=0xc7b0\n'
          'A2000: LIBDRM render=226:128 drmGetDevices2=1 drmGetDeviceFromDevId=0\n'
          'A2000: LIBDRM PASS pci=0000:01:00.0 id=10de:2531 render=226:128\n')
ENUM = ('A2000: NVK ENUM PASS pci=0000:01:00.0 render=226:128 driver=NVK '
        'device=NVIDIA RTX A2000 (NVK GA106) Mesa=Mesa 27.0.0-devel\n')
GSP = ('GA106 GSP 615.78.08 FB=6138 MiB\nGA106 R615 BooterLoad complete, GSP-RV active\n'
       'GA106 R615 INIT complete static=896 BAR1 root=0x175a2c000\n')
DEVICE = ENUM + 'A2000: NVK DEVICE PASS family=1\n'


def copies(start, sizes):
    return ''.join(f'GA106 GEM_COPY bytes={n} GET={i} chid=8 fence={0xa2000000+i:#x} direct=1\n'
                   for i, n in enumerate(sizes, start))


def scene(guest):
    pattern = importlib.import_module('check-nvk').pattern
    for frame, name in enumerate(('before.png', 'after.png'), 1):
        image = Image.new('RGB', (768, 448))
        image.paste(Image.frombytes('RGBA', (640, 384), pattern(frame), 'raw', 'BGRA'))
        image.save(guest / name)
        image.save(guest / ('cube-a.png' if frame == 1 else 'cube-b.png'))
        game = Image.new('RGB', (768, 448))
        x, color = (384, (5, 135, 189)) if frame == 1 else (464, (84, 189, 197))
        game.paste((50 * frame, 80, 120), (200, 145, 420, 230))
        game.paste(color, (x - 5, 341, x + 6, 348))
        game.save(guest / f'game-{name}')
    rgb_a = run.scanout_rgb(guest / 'game-before.png')
    rgb_b = run.scanout_rgb(guest / 'game-after.png')
    rect = dict(x=0, y=0, width=768, height=448)
    out = dict(name='DP-2', active=True, scale=1, rect=rect, transform='normal',
               current_mode=dict(width=768, height=448, refresh=60000))
    transfer = dict(rect, width=640, height=384)
    view = dict(type='floating_con', name='Nova / NVK transfer', visible=True, pid=160,
                rect=transfer, window_rect=transfer, nodes=[], floating_nodes=[])
    workspace = dict(type='workspace', name='1', nodes=[], floating_nodes=[view])
    output = dict(type='output', name=out['name'], nodes=[workspace], floating_nodes=[])
    tree = dict(type='root', nodes=[output], floating_nodes=[])
    probe = copies(2, [131072, 131072, 4, 4, 4104, 4104, 4096, 4096, 131072])
    frames = ''.join(f'GA106 GR EXEC pushes=1 ranges=36 GET={get} fence={0xa200000b+i:#x} verified\n'
                     for i, get in enumerate((12, 14, 16, 18, 20)))
    isolation = ('GA106 GEM_COPY bytes=65536 GET=21 chid=8 fence=0xa2000010 direct=1\n'
                 'GA106 GEM_COPY bytes=32768 GET=2 chid=16 fence=0xa2000002 direct=1\n'
                 'GA106 GEM_COPY bytes=49152 GET=22 chid=8 fence=0xa2000011 direct=1\n'
                 'GA106 GEM_COPY bytes=16384 GET=3 chid=16 fence=0xa2000003 direct=1\n')
    batch = (probe + 'GA106 CE upload bytes=1376256 GET=511 target=0\nGA106 KMS frame=1 stamp=45\n'
             'GA106 CE upload bytes=1376256 GET=0 target=1\nGA106 KMS frame=2 stamp=60\n'
             + frames + isolation)
    dispatch = batch + 'GA106 GR EXEC pushes=1 ranges=8 GET=30 fence=0xa200001d verified\n'
    state = 'active=1\nallocated by = sway\nsize[0]=768x448\npitch[0]=3072\n'
    return {
        'unload.log': 'GSP successfully unloaded (615.78.08)',
        'probe.log': probe,
        'render.log': RENDER + 'A2000: GEM_COPY PASS pairs=2 copies=8 max=131072 rejected=15\nA2000: BAR1 PASS size=69632 lifetime=VMA\nA2000: RAW VRAM PASS kinds=6 page=65536 export=EINVAL\nA2000: UAPI PASS\n',
        'vulkan.log': DEVICE + 'A2000: NVK COPY PASS bytes=131072 family=1 src=4092 dst=8196\n',
        'isolation.log': ENUM + ('A2000: NVK ISOLATION PASS devices=2 family=1 copies=4 order=ABAB '
                                 'timeline=4294967298,8589934594\n'),
        'wayland.log': DEVICE + ('A2000: NVK swapchain images=4 format=44\n'
                                 'A2000: NVK PRESENT frame=1\nA2000: NVK PRESENT frame=2\n'
                                 'A2000: NVK WAYLAND PASS frames=2 size=640x384\n'),
        'copies.log': batch,
        'compute.log': ENUM + ('A2000: NVK DEVICE PASS family=0\n'
                               'A2000: NVK QUEUES PASS family=0 wait=1 signal=0 point=4294967297\n'
                               'A2000: NVK chained compute PASS submissions=33\n'
                               'A2000: NVK COMPUTE PASS family=0 groups=64 local=64 words=4096 guard=4096\n'),
        'dispatch.log': dispatch,
        'video.log': ('A2000: NVK VIDEO DEVICE pci=0000:01:00.0 render=226:128 driver=NVK graphics=0 video=2\n'
                      'A2000: NVK VIDEO PASS codec=h264 profile=baseline size=128x128 format=NV12 bytes=24576 y=81 u=90 v=240\n'),
        'cube-tree.json': json.dumps(dict(view, name='vkcube')),
        'graphics.log': ('A2000: NVK GRAPHICS DEVICE pci=0000:01:00.0 render=226:128 driver=NVK family=0\n'
                         'Nova raw image index=0 kind=8 size=65536\n'
                         'A2000: NVK GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror\n'),
        'vkcube.log': 'Selected GPU 0: NVIDIA RTX A2000 (NVK GA106)',
        'dmesg.log': dispatch + 'GA106 NVDEC EXEC pushes=1 ranges=19 GET=3 chid=24 fence=0x2 verified\n'
                      'GA106 GR EXEC pushes=1 ranges=8 GET=32 fence=0xa200001e verified\nGA106 DISABLED stamp=70\n'
                      'GA106 GR EXEC pushes=1 ranges=43 GET=34 fence=0xa200001f verified\n'
                      f'GA106 VRAM frame=27 front=0 rgb={rgb_a}\n'
                      f'GA106 VRAM frame=28 front=1 rgb={rgb_b}\n'
                      'GA106 KMS frame=30 stamp=80\nGA106 DISABLED stamp=90\n',
        'arcade-tree.json': json.dumps(dict(view, name='Nova / Tide Runner', rect=rect)),
        'arcade.log': ('A2000: ARCADE DEVICE driver=NVK gpu=GA106 format=BGRA8_UNORM size=768x448 images=4\n'
                       'A2000: ARCADE READY x=384 y=342\nA2000: ARCADE KEY key=right\n'
                       'A2000: ARCADE RUN frame=14\nA2000: ARCADE MOVE key=right from=384 x=403 frame=15\n'
                       'A2000: ARCADE KEY key=left\nA2000: ARCADE MOVE key=left from=471 x=453 frame=31\n'
                       'A2000: ARCADE KEY key=esc\nA2000: ARCADE EXIT frames=44 score=22\n'),
        'vulkan-outputs.json': json.dumps([out]),
        'composition-state.txt': state,
        'compositor.log': ('Initializing DRM backend for /dev/dri/card1 (nova-drm)\n'
                           'Found matching Vulkan physical device: NVIDIA RTX A2000 (NVK GA106)\n'
                           'vulkan create_render_buffer: XR24, 768x448\n'),
        'outputs.json': json.dumps([out]),
        'tree.json': json.dumps(tree),
        'drm-state.txt': state,
        'sway.log': 'Initializing DRM backend for /dev/dri/card1 (nova-drm)\nCreating pixman renderer\n',
    }


class Runner(unittest.TestCase):
    def test_vendor_requires_both_rm_devices_and_only_nova_modules(self):
        files = {
            'modules.log': 'nova_drm 1 0\nnova_core 1 0\n',
            'vulkaninfo.log': 'driverVersion = 615.78.8.0\n',
            'render.log': 'A2000: R615 PRIME PASS shared=2 closed=unknown\n',
            'game-rm.log': '5 -> /dev/nvidia0\n6 -> /dev/nvidiactl\n',
        }
        with tempfile.TemporaryDirectory() as tmp:
            guest = Path(tmp)
            for name, value in files.items():
                (guest / name).write_text(value)
            run.validate_vendor_stack(guest)
            for name, bad in [
                ('modules.log', 'nova_core'), ('modules.log', files['modules.log'] + 'nvidia_drm 1 0'),
                ('modules.log', files['modules.log'] + 'nouveau 1 0'), ('vulkaninfo.log', 'driverVersion = 615.78.8.01'),
                ('render.log', ''), ('game-rm.log', '5 -> /dev/nvidia0'),
                ('game-rm.log', '6 -> /dev/nvidiactl'),
            ]:
                (guest / name).write_text(bad)
                with self.subTest(name=name, bad=bad), self.assertRaises(RuntimeError):
                    run.validate_vendor_stack(guest)
                (guest / name).write_text(files[name])

    def test_vendor_keeps_gr_geometry_checks_without_an_nvk_process(self):
        serial = """GA106 ZCULL geometry [208, 32, 2662, 5120, 96, 224, 1344, 16, 208, 64, 493056, 4096]
GA106 GR ZCULL bound chid=8 bytes=495616
GA106 GR ZCULL bound chid=16 bytes=495616"""
        run.validate_zcull(serial, vendor=True)
        eight = serial + ''.join(f'\nGA106 GR ZCULL bound chid={8 * i} bytes=495616' for i in range(3, 9))
        run.validate_zcull(eight, vendor=True)
        with self.assertRaises(RuntimeError):
            run.validate_zcull(serial)
        with self.assertRaises(RuntimeError):
            run.validate_zcull(serial.replace('495616','4096'), vendor=True)

    def test_mixed_validates_both_icds_users_and_compositor_directions(self):
        with tempfile.TemporaryDirectory() as tmp:
            guest = Path(tmp)
            opts = argparse.Namespace(driver='nova-kms', game='mixed', seconds=5)
            cmd = run.command(guest, guest / 'qmp.sock', opts)
            self.assertIn('a2000.mixed=1', cmd[cmd.index('-append') + 1])
            out = dict(name='DP-1', active=True, scale=1, rect=dict(x=0, y=0, width=64, height=64),
                       transform='normal', current_mode=dict(width=64, height=64, refresh=60000))
            for name, color in (('mixed-a.png', 'red'), ('mixed-b.png', 'blue'),
                                ('nvk-r615-a.png', 'green'), ('nvk-r615-b.png', 'yellow')):
                Image.new('RGB', (64, 64), color).save(guest / name)
            files = {
                'modules.log': 'nova_core 1\nnova_drm 1\n',
                'render.log': RENDER + 'A2000: R615 PRIME PASS shared=2 closed=unknown\nA2000: UAPI PASS\n',
                'unload.log': 'GSP successfully unloaded (615.78.08)\n',
                'drm-state.txt': 'active=1\n',
                'outputs.json': json.dumps([out]),
                'connector.txt': 'card1-DP-1 connected enabled\n',
                'mixed-vk-r615-u1.log': 'driverID = DRIVER_ID_NVIDIA_PROPRIETARY\ndriverVersion = 615.78.8.0\ndeviceID = 0x2531\n',
                'mixed-vk-r615-u2.log': 'driverID = DRIVER_ID_NVIDIA_PROPRIETARY\ndriverVersion = 615.78.8.0\ndeviceID = 0x2531\n',
                'mixed-vk-nvk-u1.log': 'driverName = NVK\ndeviceID = 0x2531\n',
                'mixed-vk-nvk-u2.log': 'driverName = NVK\ndeviceID = 0x2531\n',
                'sway.log': 'Found matching Vulkan physical device: NVIDIA RTX A2000\n',
                'sway-nvk.log': 'Found matching Vulkan physical device: NVIDIA RTX A2000 (NVK GA106)\n',
                'mixed-cube-nvk.log': 'Selected GPU 0: NVIDIA RTX A2000 (NVK GA106)\n',
                'mixed-cube-r615.log': 'Selected GPU 0: NVIDIA RTX A2000\n',
                'mixed-r615-on-nvk.log': 'Selected GPU 0: NVIDIA RTX A2000\n',
                'mixed-nvk-gfx-u1.log': 'A2000: NVK GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror\n',
                'mixed-nvk-gfx-u2.log': 'A2000: NVK GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror\n',
                'mixed-nvk-comp-u1.log': 'A2000: NVK COMPUTE PASS family=0 groups=64 local=64 words=4096 guard=4096\n',
                'mixed-nvk-comp-u2.log': 'A2000: NVK COMPUTE PASS family=0 groups=64 local=64 words=4096 guard=4096\n',
                'mixed-nvk-video-u2.log': 'A2000: NVK VIDEO PASS codec=h264 profile=baseline size=128x128 format=NV12 bytes=24576 y=81 u=90 v=240\n',
                'mixed-r615-gfx-u1.log': 'A2000: NVIDIA GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror\n',
                'mixed-r615-gfx-u2.log': 'A2000: NVIDIA GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror\n',
                'mixed-cuda-u1.log': 'CUDA_RESULT status=PASS device=0 kernel=mirror_square elements=65539 guard_words=253 mismatches=0\n',
                'mixed-cuda-u2.log': 'CUDA_RESULT status=PASS device=0 kernel=mirror_square elements=65539 guard_words=253 mismatches=0\n',
                'dmesg.log': ('GA106 GR EXEC pushes=1 ranges=8 GET=4 fence=0xa2000001 verified\n'
                              'GA106 NVDEC EXEC pushes=1 ranges=19 GET=3 chid=72 fence=0x2 verified\n'
                              'GA106 DISABLED stamp=10\nGA106 DISABLED stamp=20\n'),
            }
            for name, content in files.items():
                (guest / name).write_text(content)
            serial = (GSP + 'A2000: BOOT kernel=7.4 driver=nova-kms\n'
                      'GA106 CE bound external PDB methods=20480 flags=0x9\n' +
                      ''.join('GA106 CE bound external PDB methods=20480 flags=0x8\n' for _ in range(8)) +
                      'GA106 ZCULL geometry [208, 32, 2662, 5120, 96, 224, 1344, 16, 208, 64, 493056, 4096]\n' +
                      ''.join(f'GA106 GR ZCULL bound chid={8 * i} bytes=495616\n' for i in range(1, 9)) +
                      'GA106 displays supported=0xff00 connected=0x800\nGA106 DRM sink 0x800 EDID 256 bytes\n'
                      'A2000: RENDER /sys/devices/0000:01:00.0/drm/renderD128\n'
                      'GA106 CE bytes=4096 GET=1 fence=0xa2000001 verified\n'
                      'A2000: DRM card1 driver=nova-kms pci=0000:01:00.0\n'
                      'A2000: MIXED ENUM PASS users=2 icds=2\nA2000: READY\n'
                      'GA106 GR EXEC pushes=1 ranges=8 GET=4 fence=0xa2000001 verified\n'
                      'GA106 NVDEC EXEC pushes=1 ranges=19 GET=3 chid=72 fence=0x2 verified\n'
                      'A2000: MIXED CONCURRENT PASS jobs=11 users=2\nGA106 DISABLED stamp=10\n'
                      'A2000: MIXED REVERSE COMPOSITE PASS\nGA106 DISABLED stamp=20\n'
                      'A2000: MIXED VERIFIED\nA2000: PROBE PASS\nA2000: PASS\nPower down\n')
            res = run.validate('nova-kms', serial, guest, mixed=True)
            self.assertEqual(res['concurrent_jobs'], 11)
            (guest / 'mixed-cuda-u2.log').write_text('CUDA_RESULT status=FAIL\n')
            with self.assertRaises(RuntimeError):
                run.validate('nova-kms', serial, guest, mixed=True)

    def test_cyberpunk_requires_executed_commands_and_kms_progress(self):
        serial = """A2000: CYBERPUNK WINDOW sample=6
GA106 KMS frame=30 stamp=42 uploaded_bytes=400
GA106 GR EXEC pushes=7 fence=0xa200c800 verified
GA106 KMS frame=60 stamp=74 uploaded_bytes=900
A2000: CYBERPUNK BENCHMARK FINISHED
GA106 DISABLED stamp=82"""
        run.validate_game_scanout(serial)
        vendor = serial.replace('GA106 GR EXEC pushes=7 fence=0xa200c800 verified',
            'A2000: CYBERPUNK R615 RM client verified pid=316\n'
            'GA106 R615 GR pid=316 chid=143 fifo=0x4dd0000 gp=0x500000004\n'
            'GA106 R615 GR pid=316 chid=143 fifo=0x4dd0000 gp=0x900000009')
        vendor = vendor.replace('GA106 DISABLED',
            'GA106 R615 retire chid=143 token=0x8f engine=1 fifo=0x4dd0000 cursors=Ok(1500000015)\n'
            'GA106 DISABLED')
        run.validate_game_scanout(vendor, vendor=True)
        # Direct zero-copy tiled VRAM scanout advances frame/stamp without increasing COPY2 uploaded_bytes.
        direct_vendor = 'GA106 DIRECT KMS head=0 frame=1 handle=0xc2800001 tiled=true\n' + vendor.replace('uploaded_bytes=900', 'uploaded_bytes=400')
        run.validate_game_scanout(direct_vendor, vendor=True)
        with self.assertRaises(RuntimeError):
            run.validate_game_scanout(direct_vendor.replace('stamp=74', 'stamp=42'), vendor=True)
        for bad in (serial, vendor.replace('verified', 'missing'), vendor.replace('engine=1', 'engine=11'),
                    vendor.replace('verified pid=316', 'verified pid=317'),
                    vendor.replace('0x900000009', '0x900000004'), vendor.replace('retire chid=143', 'retire chid=144'),
                    vendor.replace('1500000015', '0'), vendor.replace('1500000015', '1500000014')):
            with self.assertRaises(RuntimeError):
                run.validate_game_scanout(bad, vendor=True)
        diagnostic = serial.replace('BENCHMARK', 'SCANOUT')
        run.validate_game_scanout(diagnostic, scanout=True)
        with self.assertRaises(RuntimeError):
            run.validate_game_scanout(diagnostic)
        with self.assertRaises(RuntimeError):
            run.validate_game_scanout(serial, scanout=True)
        for old, new in [('900', '400'), ('stamp=74', 'stamp=42'), ('verified', 'fault'),
                         ('frame=60', 'frame=29'), ('DISABLED', 'ACTIVE'),
                         ('stamp=82', 'stamp=71'), ('sample=', ''), ('FINISHED', 'STARTED')]:
            with self.subTest(old=old), self.assertRaises(RuntimeError):
                run.validate_game_scanout(serial.replace(old, new))
        for error in ('MMU_FAULT_QUEUED', 'RC_TRIGGERED'):
            with self.assertRaises(RuntimeError):
                run.validate_game_scanout(serial + error)

    def test_only_send_space_for_visible_game_intro(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(run.subprocess, 'run') as ocr:
            path = Path(temp) / 'cyber-44.png'
            Image.new('RGB', (1920, 1280)).save(path)
            tree = dict(app_id='cyberpunk2077.exe', visible=True, output_width=960,
                        rect=dict(x=0, y=0, width=643, height=376))
            for app, visible in [('other', True), ('cyberpunk2077.exe', False)]:
                path.with_suffix('.json').write_text(json.dumps(dict(tree, app_id=app, visible=visible)))
                self.assertFalse(run.continue_prompt(path))
            ocr.assert_not_called()
            path.with_suffix('.json').write_text(json.dumps(tree))
            for caption in (b'', b'CD PROJEKT RED USER AGREEMENT', b'PRESS ENTER TO ACCEPT',
                            b'PRESS\n TO CONTINUE', b'CONTINUE'):
                ocr.return_value.stdout = caption
                self.assertFalse(run.continue_prompt(path))
            ocr.return_value.stdout = b'PRESS [--] TO CONTINUE.'
            self.assertTrue(run.continue_prompt(path))

    def test_cyberpunk_scanout_needs_ordered_matching_front_buffers(self):
        with tempfile.TemporaryDirectory() as temp:
            guest = Path(temp)
            for n, color in [(42, 'red'), (46, 'blue')]:
                Image.new('RGB', (96, 64), color).save(guest / f'cyber-{n}.png')
            a, b = [run.scanout_rgb(guest / f'cyber-{n}.png') for n in (42, 46)]
            serial = (f'GA106 VRAM frame=301 front=0 rgb={a}\nA2000: CYBERPUNK WINDOW sample=42\n'
                      f'GA106 VRAM frame=312 front=1 rgb={b}\nA2000: CYBERPUNK WINDOW sample=46\n')
            pair = run.check_game_pixels(serial, guest, 42)
            self.assertEqual((pair['before']['frame'], pair['after']['frame']), (301, 312))
            for old, new in [('front=1', 'front=0'), ('301', '313'), ('301', '255'),
                             (b, a), ('sample=42', 'sample=40'), (a, '0' * 16)]:
                with self.subTest(old=old), self.assertRaises(RuntimeError):
                    run.check_game_pixels(serial.replace(old, new), guest, 42)
            with self.assertRaises(RuntimeError):
                run.check_game_pixels(serial, guest, None)

    def test_benchmark_scanout_requires_late_scene_matches(self):
        serial = ''
        with tempfile.TemporaryDirectory() as temp:
            guest = Path(temp)
            for n in (10, 20, 70, 80, 90, 100):
                capture = guest / f'cyber-{n}.png'
                Image.new('RGB', (96, 64), (n, 0, 0)).save(capture)
                serial += (f'GA106 VRAM frame={n + 300} front=1 rgb={run.scanout_rgb(capture)}\n'
                           f'A2000: CYBERPUNK WINDOW sample={n}\n')
            end = 'A2000: CYBERPUNK BENCHMARK FINISHED'
            with self.assertRaises(RuntimeError):
                run.check_benchmark_pixels(serial, guest)
            matches = run.check_benchmark_pixels(serial + end, guest)
            self.assertEqual([m['sample'] for m in matches], [70, 80, 90, 100])
            for n in (90, 100):
                Image.new('RGB', (96, 64)).save(guest / f'cyber-{n}.png')
            with self.assertRaises(RuntimeError):
                run.check_benchmark_pixels(serial + end, guest)

    def test_cuda_requires_compute_readback_and_matching_kernel(self):
        log = ('CUDA_DEVICE device=0 pci=0000:01:00.0 name=NVIDIA RTX A2000\n' +
               ''.join(f'CUDA_STEP name={step}\n' for step in
                       'init context module upload launch sync download verify release'.split()) +
               'CUDA_RESULT status=PASS device=0 kernel=mirror_square elements=65539 guard_words=253 mismatches=0\n')
        with tempfile.TemporaryDirectory() as tmp:
            guest = Path(tmp)
            (guest / 'render.log').write_text(RENDER + 'A2000: UAPI PASS\nA2000: R615 PRIME PASS shared=2 closed=unknown\n')
            (guest / 'unload.log').write_text('GSP successfully unloaded (615.78.08)')
            for driver in ('nova-kms', 'nvidia'):
                opts = argparse.Namespace(driver=driver, game='cuda', seconds=5)
                cmd = run.command(guest, guest / 'qmp.sock', opts)
                self.assertIn('a2000.cuda=1', cmd[cmd.index('-append') + 1])
                self.assertFalse(any('mount_tag=game' in arg for arg in cmd))
                serial = (f'A2000: BOOT kernel=7.3 driver={driver}\nA2000: DRM card0 driver={driver} pci=0000:01:00.0\n'
                          'A2000: CUDA VERIFIED\nA2000: PASS\nPower down\n')
                modules = 'nvidia 1\nnvidia_uvm 1\nnvidia_drm 1\n'
                if driver == 'nova-kms':
                    modules = 'nova_core 1\nnova_drm 1\n'
                    serial += (GSP + 'GA106 displays supported=0x1 connected=0x0\nA2000: PROBE PASS\n'
                               'A2000: RENDER renderD128\nGA106 CE bytes=4096 GET=1 fence=0xa2000001 verified\n')
                (guest / 'modules.log').write_text(modules)
                (guest / 'cuda.log').write_text(log)
                self.assertEqual(run.validate(driver, serial, guest, cuda=True)['kernel'], 'mirror_square')
                for bad in (log + log, log.replace('01:00.0', '02:00.0'), log.replace('launch', 'skip'),
                            log.replace('mismatches=0', 'mismatches=1'), log.replace('65539', '0')):
                    (guest / 'cuda.log').write_text(bad)
                    with self.assertRaises(RuntimeError):
                        run.validate(driver, serial, guest, cuda=True)
                (guest / 'cuda.log').write_text(log)
                (guest / 'modules.log').write_text(modules + ('nvidia_uvm 1' if driver == 'nova-kms' else 'nova_core 1'))
                with self.assertRaises(RuntimeError):
                    run.validate(driver, serial, guest, cuda=True)

    def test_icd_needs_official_driver_device_and_rm_ioctls(self):
        with tempfile.TemporaryDirectory() as tmp:
            guest = Path(tmp)
            for driver in ('nova-kms', 'nvidia'):
                opts = argparse.Namespace(driver=driver, game='icd', seconds=5)
                cmd = run.command(guest, guest / 'qmp.sock', opts)
                self.assertIn('a2000.icd=1', cmd[cmd.index('-append') + 1])
                self.assertFalse(any('mount_tag=game' in arg for arg in cmd))
                opts.game = 'icd-draw'
                cmd = run.command(guest, guest / 'qmp.sock', opts)
                self.assertIn('a2000.icd-draw=1', cmd[cmd.index('-append') + 1])
            log = ('driverID = DRIVER_ID_NVIDIA_PROPRIETARY\ndeviceID = 0x2531\n'
                   'driverVersion = 615.78.8.0\ndeviceName = NVIDIA RTX A2000\n')
            marker = 'A2000: ICD VERIFIED'
            (guest / 'icd.log').write_text(log)
            (guest / 'icd-nodes.log').write_text('/dev/nvidiactl\n/dev/nvidia0\n')
            trace = guest / 'icd-trace.log'
            trace.write_text('ioctl(5</dev/nvidiactl<char 195:255>>, ... )\nopenat(..., "/dev/nvidia0")')
            run.validate_icd('nvidia', marker, guest)
            with self.assertRaises(RuntimeError):
                run.validate_icd('nvidia', marker, guest, draw=True)
            (guest / 'icd.log').write_text(log +
                'A2000: NVIDIA GRAPHICS DEVICE pci=0000:01:00.0 driver=NVIDIA family=0\n'
                'A2000: NVIDIA TRIANGLE PASS inside=1152 outside=2944\n'
                'A2000: NVIDIA TEXTURE PASS inside=1152 outside=2944\n'
                'A2000: NVIDIA GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror\n')
            run.validate_icd('nvidia', marker, guest, draw=True)
            for old, new in (('PROPRIETARY', 'NVK'), ('2531', '1234'), ('615.', '570.')):
                (guest / 'icd.log').write_text(log.replace(old, new))
                with self.assertRaises(RuntimeError):
                    run.validate_icd('nvidia', marker, guest)
            (guest / 'icd.log').write_text(log)
            trace.write_text('openat(..., "/dev/nvidiactl")\nopenat(..., "/dev/nvidia0")')
            with self.assertRaises(RuntimeError):
                run.validate_icd('nvidia', marker, guest)

    def test_vram_needs_verified_coverage_and_no_bit_errors(self):
        with tempfile.TemporaryDirectory() as tmp:
            guest = Path(tmp)
            opts = argparse.Namespace(driver='nvidia', game='vram', seconds=5)
            cmd = run.command(guest, guest / 'qmp.sock', opts)
            self.assertIn('a2000.vram=1', cmd[cmd.index('-append') + 1])
            self.assertFalse(any('mount_tag=game' in arg for arg in cmd))
            log = guest / 'vram.log'
            sample = ('VRAM_RESULT status=PASS device=0 total_bytes=6442450944 free_bytes=5368709120 '
                      'reserved_bytes=536870912 tested_bytes=4831838208 blocks=72 patterns=3 '
                      'reads=2 mismatches=0 unstable=0 elapsed_ms=12000\n')
            log.write_text(sample)
            self.assertEqual(run.validate_vram(guest)['blocks'], 72)
            for old, new in [('4831838208', '3221225472'), ('PASS', 'FAIL'), ('mismatches=0', 'mismatches=1'),
                             ('unstable=0', 'unstable=1'), ('reads=2', 'reads=1'), ('patterns=3', 'patterns=1')]:
                log.write_text(sample.replace(old, new))
                with self.assertRaises(RuntimeError):
                    run.validate_vram(guest)

    def test_lost_progress_pipe_does_not_interrupt_teardown(self):
        with patch.object(run.os, 'write', side_effect=BrokenPipeError) as send:
            run.relay_progress('A2000: NVK WAYLAND PASS frames=2 size=640x384')
            run.relay_progress('nova-core: GA106 DISABLED stamp=123')
            self.assertEqual(send.call_count, 2)

    def test_cyberpunk_requires_motion_inside_game_content(self):
        with tempfile.TemporaryDirectory() as temp:
            guest = Path(temp)
            log = ('A2000: GAME EXEC pid=12\nNVIDIA RTX A2000 (NVK GA106)\n'
                   'vkd3d-proton:d3d12_device_caps_init_shader_model\nA2000: GAME EXIT status=0\n')
            (guest / 'game.log').write_text(log)
            rect = dict(x=0, y=0, width=640, height=376)
            tree = dict(rect=rect, visible=True, app_id='cyberpunk2077.exe', output_width=960)
            frame = Image.new('L', (960, 640))
            for n in (10, 20):
                (guest / f'cyber-{n}.json').write_text(json.dumps(tree))
                frame.paste('white', (0, 0, n * 10, 30))
                frame.paste('white', (640, 0, 640 + n * 10, 640))
                frame.save(guest / f'cyber-{n}.png')
            with self.assertRaises(RuntimeError):
                run.validate_cyberpunk(guest)
            gradient = Image.linear_gradient('L').resize((580, 280))
            for n in (10, 20):
                frame.paste(gradient, (24, 50))
                frame.save(guest / f'cyber-{n}.png')
            with self.assertRaises(RuntimeError):
                run.validate_cyberpunk(guest)
            frame.paste(gradient.rotate(180), (24, 50))
            frame.save(guest / 'cyber-20.png')
            run.validate_cyberpunk(guest)
            (guest / 'game.log').write_text(log + 'Nova EXEC Gr failed Input/output error')
            with self.assertRaises(RuntimeError):
                run.validate_cyberpunk(guest)

    def test_game_keyboard(self):
        for key in ('right', 'left', 'r', 'space', 'esc'):
            qcode = 'spc' if key == 'space' else key
            self.assertEqual(run.game_key(key)['keys'], [dict(type='qcode', data=qcode)])

    def test_incomplete_bridge_assignment(self):
        gpu = run.vfio.GPU
        bars = ('86000000 86ffffff 40200\n4810000000 481fffffff 14220c\n0 0 0\n'
                '4820000000 4821ffffff 14220c')
        iomem = (f'  86000000-86ffffff : {gpu}\n   4810000000-481fffffff : {gpu}\n'
                 f'    4820000000-4821ffffff : {gpu}\n')
        run.check_bars(gpu, bars, iomem)
        for invalid in [iomem.replace(gpu, 'System RAM'), iomem.splitlines()[0],
                        iomem.replace('86ffffff', '86fffffe')]:
            with self.assertRaises(RuntimeError):
                run.check_bars(gpu, bars, invalid)

    def test_no_emulated_gpu_or_host_root_share(self):
        out = Path('/tmp/unit')
        opts = argparse.Namespace(driver='nova', seconds=5)
        args = run.command(out, out / 'qmp.sock', opts)
        self.assertEqual(args[args.index('-vga') + 1], 'none')
        self.assertEqual(args[args.index('-display') + 1], 'none')
        self.assertEqual(args[args.index('-nic') + 1], 'none')
        self.assertEqual(args.count('-virtfs'), 1)
        self.assertIn('path=/tmp/unit/guest,', args[args.index('-virtfs') + 1])
        functions = [a for a in args if a.startswith('vfio-pci,')]
        self.assertEqual(len(functions), 2)
        self.assertIn('multifunction=on,rombar=0', functions[0])
        self.assertIn('addr=0x0.1', functions[1])

    def test_guest_console_includes_init_markers_and_nova_diagnostics(self):
        out = Path('/tmp/unit')
        for driver in ('nvidia', 'nouveau', 'nova', 'nova-kms'):
            opts = argparse.Namespace(driver=driver, seconds=5)
            args = run.command(out, out / 'qmp.sock', opts)
            cmdline = args[args.index('-append') + 1].split()
            level, = [int(x.split('=')[1]) for x in cmdline if x.startswith('loglevel=')]
            self.assertGreater(level, 6 if driver.startswith('nova') else 5)
            self.assertIn('printk.devkmsg=on', cmdline)

    def test_instrumentation_is_opt_in_for_read_only_game(self):
        out = Path('/tmp/unit')
        for game in run.GAME_TESTS:
            opts = argparse.Namespace(driver='nova-kms', game=game, seconds=5)
            args = run.command(out, out / 'qmp.sock', opts, out / 'volume' / 'game')
            self.assertEqual(args[args.index('-m') + 1], '16384')
            self.assertEqual(args.count('-virtfs'), 2)
            self.assertIn('mount_tag=game,readonly=on', args[args.index('-virtfs') + 1])
            cmdline = args[args.index('-append') + 1].split()
            diagnostics = [option for option in cmdline if option.startswith('a2000.cyberpunk')]
            self.assertEqual(diagnostics, [] if game == 'cyberpunk' else [f'a2000.{game}=1'])

    def test_play_input_is_scoped_to_the_current_vm(self):
        import play
        import socket
        from unittest.mock import Mock

        with tempfile.TemporaryDirectory() as tmp, patch.object(play.time, 'sleep'):
            out = Path(tmp)
            (out / 'guest').mkdir()
            qmp = Mock()
            control = play.Controller(out, qmp)
            with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as client:
                def send(data, deadline=float('inf')):
                    client.sendto(data, str(control.path))
                    control.update(deadline)
                send(b'ret')
                control.sample = 57
                send(b'quit system_reset send-key')
                send(b'ret', deadline=0)
                send(b'ret ' * 65)
                qmp.call.assert_not_called()
                send(b'x25')
                self.assertEqual([c.args[1]['events'][0]['data']['value']
                                  for c in qmp.call.call_args_list], [12, 12, 1])
                send(b'finish finish ret')
                send(b'ret')
                self.assertEqual(qmp.call.call_count, 3)
                self.assertTrue((out / 'guest/stop-play').is_file())
                control.close()
                self.assertFalse(control.path.exists())
            actions = (out / 'actions.jsonl').read_text().splitlines()
            self.assertEqual([json.loads(a)['action'] for a in actions], ['x25', 'finish'])

    def test_probe_is_distinct_from_reference(self):
        with tempfile.TemporaryDirectory() as tmp:
            guest = Path(tmp)
            (guest / 'unload.log').write_text('GSP successfully unloaded (615.78.08)')
            (guest / 'render.log').write_text(RENDER + 'A2000: UAPI PASS\n')
            serial = GSP + ('A2000: BOOT kernel=7.4 driver=nova\nA2000: RENDER renderD128\n'
                      'GA106 CE roundtrip bytes=65536 passes=256 GET=1 fence=0xa2000201 verified\n'
                      'GA106 CE bytes=4096 GET=1 fence=0xa2000001 verified\n'
                      'GA106 C67D GET=100 completions=2\n'
                      'GA106 BAR1 test image 1920x1280 at 0x16d840000 bytes=9830400\n'
                      'GA106 BAR1 test image 1920x1280 at 0x16e840000 bytes=9830400\n'
                      'GA106 C67E assembly verified GET=276\nGA106 IMP approved\n'
                      'GA106 PRESENT display=0x800 stamp=10 hold=5s\n'
                      'GA106 VRAM rows=1280 bad_samples=0 physical_bad=0\n'
                      'GA106 VRAM rows=1280 bad_samples=0 physical_bad=0\n'
                      'GA106 FLIPS count=80 wraps=2 stamp=20 GET=500\n'
                      'GA106 DISABLED stamp=30\n'
                      'GA106 displays supported=0xff00 connected=0x800\n'
                      'GA106 DRM sink 0x800 EDID 256 bytes\n'
                      'A2000: PROBE PASS\nA2000: PASS\nreboot: Power down\n')
            run.validate('nova', serial, guest)
            for bad in ('stamp=10', 'stamp=9'):
                with self.assertRaises(RuntimeError):
                    run.validate('nova', serial.replace('stamp=30', bad), guest)
            for old, bad in [('physical_bad=0', 'physical_bad=820'), ('physical_bad=0', 'physical_bad=01'),
                             ('0x16d840000', '0x16e840000'), ('rows=1280', 'rows=1279'),
                             ('count=80', 'count=79'), ('wraps=2', 'wraps=1'), ('stamp=20', 'stamp=10'),
                             ('stamp=20', 'stamp=31'), ('GET=500', 'GET=5000'), ('driver=nova', 'driver=nova-kms')]:
                with self.assertRaises(RuntimeError):
                    run.validate('nova', serial.replace(old, bad, 1), guest)
            for marker in ('615.78.08', 'BooterLoad complete', 'INIT complete', 'roundtrip', 'CE bytes', 'fence=0xa2000001', 'VRAM rows', 'PRESENT', 'FLIPS', 'C67E', 'DISABLED', 'C67D', 'IMP',
                           'RENDER', 'DRM sink', 'PROBE PASS', 'Power down'):
                with self.assertRaises(RuntimeError):
                    run.validate('nova', serial.replace(marker, '', 1), guest)
            with self.assertRaises(RuntimeError):
                run.validate('nouveau', serial, guest)
            with self.assertRaises(RuntimeError):
                run.validate('nova', serial + 'BUG: kernel', guest)
            (guest / 'render.log').write_text(RENDER)
            with self.assertRaises(RuntimeError):
                run.validate('nova', serial, guest)

    def test_sway_pixman_and_nvk_have_distinct_criteria(self):
        serial = GSP + ('A2000: BOOT kernel=7.4 driver=nova-kms\n'
                  'GA106 CE bound external PDB methods=20480 flags=0x9\n'
                  'GA106 CE bound external PDB methods=20480 flags=0x8\n'
                  'GA106 CE bound external PDB methods=20480 flags=0x8\n'
                  'GA106 ZCULL geometry [208, 32, 2662, 5120, 96, 224, 1344, 16, 208, 64, 493056, 4096]\n'
                  'GA106 GR ZCULL bound chid=8 bytes=495616\nGA106 GR ZCULL bound chid=16 bytes=495616\n'
                  'Nova NVK ZCULL regions=16 aliquots=5120 save=493056\n'
                  'GA106 displays supported=0xff00 connected=0x800\nGA106 DRM sink 0x800 EDID 256 bytes\n'
                  'A2000: RENDER /sys/devices/0000:01:00.0/drm/renderD128\n'
                  'GA106 CE bytes=4096 GET=1 fence=0xa2000001 verified\n'
                  'A2000: GEM_COPY [2.8] nova-core: GA106 GEM_COPY bytes=4\nPASS pairs=2\n'
                  'A2000: DRM card1 driver=nova-kms pci=0000:01:00.0\n'
                  'A2000: CONNECTOR /sys/class/drm/card1-DP-2/status connected\nA2000: OUTPUT DP-2\n'
                  'A2000: READY\nA2000: NVK GRAPHICS PASS frames=60\nA2000: PROBE PASS\nA2000: PASS\nreboot: Power down\n')
        with tempfile.TemporaryDirectory() as tmp:
            guest = Path(tmp)
            files = scene(guest)
            for name, data in files.items():
                (guest / name).write_text(data)
            run.validate('nova-kms', serial, guest)
            stamped = serial.replace('A2000: ', '[    8.175936] A2000: ')
            self.assertEqual(run.guest_markers(stamped), serial)
            self.assertEqual(run.guest_markers('[ 12.324] nova: KMS'), '[ 12.324] nova: KMS')
            run.validate('nova-kms', stamped, guest)
            split = serial.replace('A2000: OUTPUT', 'A20[ 8.175936] nova-drm: GA106 DMA\n00: OUTPUT')
            connector = guest / 'connector.txt'
            connector.write_text('card1-DP-2 connected enabled\n')
            run.validate('nova-kms', split, guest)
            for text in ('card0-DP-2 connected enabled', 'card1-DP-1 connected enabled',
                         'card1-DP-2 disconnected enabled', 'card1-DP-2 connected disabled'):
                connector.write_text(text)
                with self.assertRaises(RuntimeError):
                    run.validate('nova-kms', serial, guest)
            connector.unlink()
            for marker in ('RENDER', 'PROBE PASS', 'READY', 'OUTPUT', 'CONNECTOR', 'pci=', 'CE bytes',
                           'flags=0x9', 'flags=0x8', 'ZCULL geometry', 'bound chid=16', 'save=493056', '495616'):
                with self.subTest(serial=marker), self.assertRaises(RuntimeError):
                    run.validate('nova-kms', serial.replace(marker, ''), guest)
            for name, marker, replacement in [
                ('video.log', 'y=81', 'y=0'), ('dmesg.log', 'NVDEC EXEC', 'NVDEC WFI'),
                ('graphics.log', 'kind=8', 'kind=0'), ('graphics.log', '8192', '8191'), ('vkcube.log', 'NVK', 'software'),
                ('compute.log', 'wait=1 signal=0', 'wait=0 signal=0'),
                ('compute.log', 'submissions=33', 'submissions=32'),
                ('compute.log', 'family=0', 'family=1'), ('compute.log', 'words=4096', 'words=4095'),
                ('compute.log', '226:128', '226:130'), ('dispatch.log', 'GR EXEC', 'GR REPORT'),
                ('probe.log', 'bytes=131072', 'bytes=1310720'), ('probe.log', 'chid=8', 'chid=1'),
                ('probe.log', 'GET=9', 'GET=8'), ('probe.log', '0xa2000003', '0xa2000002'),
                ('probe.log', 'GET=10', 'GET=9'), ('probe.log', 'direct=1', 'direct=0'),
                ('render.log', 'PTIMER PASS', 'PTIMER FAIL'), ('render.log', 'delta=9696', 'delta=0'),
                ('render.log', 'UAPI PASS', 'UAPI FAIL'),
                ('render.log', 'BAR1 PASS', 'BAR1 FAIL'),
                ('render.log', 'GEM_MAP', 'MAP'), ('render.log', 'TOPOLOGY', 'TOPO'),
                ('render.log', 'LIBDRM PASS', 'LIBDRM FAIL'),
                ('render.log', 'GEM_COPY PASS', 'GEM_COPY FAIL'), ('render.log', 'copies=8', 'copies=1'),
                ('render.log', 'rejected=15', 'rejected=150'),
                ('vulkan.log', 'NVK ENUM', 'OTHER ENUM'), ('vulkan.log', '226:128', '226:129'),
                ('vulkan.log', 'NVK COPY PASS', 'NVK COPY FAIL'), ('vulkan.log', 'bytes=131072', 'bytes=4'),
                ('wayland.log', '0000:01:00.0', '0000:02:00.0'), ('wayland.log', 'family=1', 'family=0'),
                ('wayland.log', 'driver=NVK', 'driver=other'),
                ('wayland.log', 'PRESENT frame=2', 'PRESENT frame=1'),
                ('wayland.log', 'WAYLAND PASS', 'WAYLAND FAIL'), ('wayland.log', '640x384', '320x384'),
                ('isolation.log', '226:128', '226:129'), ('isolation.log', 'ISOLATION PASS', 'ISOLATION FAIL'),
                ('isolation.log', 'order=ABAB', 'order=AABB'), ('isolation.log', 'family=1', 'family=0'),
                ('isolation.log', '4294967298,8589934594', '2,2'),
                ('isolation.log', '8589934594', '4294967298'),
                ('dmesg.log', 'GET=21', 'GET=20'), ('dmesg.log', 'GET=2 chid=16', 'GET=2 chid=8'),
                ('dmesg.log', 'GET=22', 'GET=3'), ('dmesg.log', 'bytes=16384', 'bytes=32768'),
                ('dmesg.log', '0xa2000011 direct=1', '0xa2000011'),
                ('dmesg.log', 'chid=16 fence=0xa2000003 direct=1', 'chid=16 fence=0xa2000003 direct=0'),
                ('dmesg.log', 'chid=16 fence=0xa2000002', 'chid=16 fence=0xa2000003'),
                ('dmesg.log', 'GET=20', 'GET=19'), ('dmesg.log', '0xa200000f', '0xa200000e'),
                ('dmesg.log', 'bytes=65536 GET=21', 'bytes=131072 GET=21'),
                ('dmesg.log', 'target=1', 'target=0'), ('dmesg.log', 'GET=0 target=', 'GET=511 target='),
                ('dmesg.log', '1376256', '4096'), ('drm-state.txt', '3072', '3136'),
                ('dmesg.log', 'front=1', 'front=0'), ('dmesg.log', 'rgb=', 'absent='),
                ('dmesg.log', 'VRAM frame=28', 'VRAM frame=26'),
                ('dmesg.log', 'stamp=70', 'stamp=60'), ('dmesg.log', 'DISABLED', 'blank'),
                ('dmesg.log', 'stamp=90', 'stamp=80'), ('dmesg.log', 'stamp=80', 'stamp=69'),
                ('dmesg.log', 'KMS frame=30', 'frame=30'), ('dmesg.log', 'DISABLED stamp=90', ''),
                ('dmesg.log', '0xa200001f verified', '0xa200001f timeout'),
                ('dmesg.log', '0xa200001e verified', '0xa200001e timeout'),
                ('compositor.log', 'card1', 'card0'), ('compositor.log', 'NVK GA106', 'llvmpipe'),
                ('compositor.log', 'vulkan create_render_buffer', 'pixman'),
                ('composition-state.txt', 'active=1', 'self_refresh_active=1'),
                ('composition-state.txt', 'sway', 'other'), ('composition-state.txt', '768x448', '640x384'),
                ('vulkan-outputs.json', 'DP-2', 'DP-3'), ('vulkan-outputs.json', '60000', '30000'),
                ('arcade.log', 'driver=NVK', 'driver=other'), ('arcade.log', 'KEY key=left', 'KEY key=r'),
                ('arcade.log', 'x=403', 'x=365'), ('arcade.log', 'x=453', 'x=487'),
                ('arcade.log', 'frame=31', 'frame=15'), ('arcade.log', 'key=esc', 'key=right'),
                ('arcade.log', 'EXIT', 'HANG'), ('arcade-tree.json', 'Tide Runner', 'other'),
                ('arcade-tree.json', '"visible": true', '"visible": false'),
                ('dmesg.log', 'stamp=60', 'stamp=45'), ('dmesg.log', 'frame=2', 'frame=1'),
                ('sway.log', 'pixman', 'vulkan'), ('sway.log', 'card1', 'card0'),
                ('drm-state.txt', 'active=1', 'active=0'), ('drm-state.txt', 'sway', 'other'),
                ('tree.json', '"visible": true', '"visible": false'),
                ('tree.json', 'Nova / NVK transfer', 'other'),
                ('tree.json', '"x": 0', '"x": 129'),
                ('tree.json', '"y": 0', '"y": -1'),
                ('outputs.json', 'DP-2', 'DP-20'), ('unload.log', 'successfully', 'never'),
            ]:
                self.assertIn(marker, files[name])
                (guest / name).write_text(files[name].replace(marker, replacement, 1))
                with self.subTest(file=name, marker=marker), self.assertRaises(RuntimeError):
                    run.validate('nova-kms', serial, guest)
                (guest / name).write_text(files[name])
            extra = 'A2000: ARCADE KEY key=r\nA2000: ARCADE READY x=384 y=342\nA2000: ARCADE KEY key=right\n'
            (guest / 'arcade.log').write_text(files['arcade.log'].replace('A2000: ARCADE KEY key=esc',
                                                                         extra + 'A2000: ARCADE KEY key=esc'))
            run.validate('nova-kms', serial, guest)
            for name in ('cube-b.png', 'game-after.png'):
                saved = (guest / name).read_bytes()
                old = 'cube-a.png' if name == 'cube-b.png' else 'game-before.png'
                with Image.open(guest / old) as stale:
                    stale.paste('white', (600, 4, 606, 13))
                    stale.save(guest / name)
                with self.subTest(stale=name), self.assertRaises(RuntimeError):
                    run.validate('nova-kms', serial, guest)
                (guest / name).write_bytes(saved)
            reference = serial.replace('driver=nova-kms', 'driver=nouveau')
            (guest / 'vulkaninfo.log').write_text('driverName = NVK\ndeviceID = 0x2531\n')
            run.validate('nouveau', reference, guest)
            (guest / 'vulkaninfo.log').write_text('driverName = other\ndeviceID = 0x2531\n')
            with self.assertRaises(RuntimeError):
                run.validate('nouveau', reference, guest)
            with Image.open(guest / 'after.png') as after:
                # Misinterpreting BGRA as RGBA changes both reference colours.
                r, g, b = after.split()
                Image.merge('RGB', (b, g, r)).save(guest / 'after.png')
            with self.assertRaises(RuntimeError):
                run.validate('nova-kms', serial, guest)
            with Image.open(guest / 'before.png') as before:
                # An unrelated clock update must not qualify a stale swapchain.
                before.paste('white', (600, 4, 606, 13))
                before.save(guest / 'after.png')
            with self.assertRaises(RuntimeError):
                run.validate('nova-kms', serial, guest)
            (guest / 'after.png').write_bytes((guest / 'before.png').read_bytes())
            with self.assertRaises(RuntimeError):
                run.validate('nova-kms', serial, guest)


if __name__ == '__main__':
    unittest.main()
