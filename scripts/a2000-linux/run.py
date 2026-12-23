"""Linux A2000 guest on the reserved Mind fixture. Only the VM phase needs root."""
import argparse
import fcntl
import hashlib
import importlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
LOGS = ROOT / 'target/xtask/logs'
sys.path.insert(0, str(ROOT / 'scripts'))
vfio = importlib.import_module('vfio-gpu')
VARS = Path('/usr/share/edk2/x64/OVMF_VARS.4m.fd')
ICD_TESTS = ('icd', 'icd-draw')
R615_TESTS = (*ICD_TESTS, 'cuda', 'cuda-ai')
MIXED = 'mixed'
MULTIMON = 'multimon'
ECOSYSTEM = 'ecosystem'
SCANOUT = 'cyberpunk-scanout'
BENCH_VRAM = 'cyberpunk-vram'
PLAY = 'cyberpunk-play'
R615 = 'cyberpunk-r615'
R615_VRAM = 'cyberpunk-r615-vram'
DLSS = 'cyberpunk-dlss'
DLSS_VRAM = 'cyberpunk-dlss-vram'
VENDOR_GAMES = (R615, R615_VRAM)
DLSS_GAMES = (DLSS, DLSS_VRAM)
BENCHMARKS = ('cyberpunk', *VENDOR_GAMES, *DLSS_GAMES, BENCH_VRAM)
GAME_TESTS = (*BENCHMARKS, SCANOUT, PLAY)


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def check_bars(bdf, resources, iomem):
    # A tunneled bridge can enumerate before its endpoint, leaving BARs in RAM.
    for index in ((0, 1, 3) if bdf == vfio.GPU else (0,)):
        start, end, flags = (int(value, 16) for value in resources.splitlines()[index].split())
        if not (start and end >= start and flags & 0x200 and
                re.search(rf'^ *0*{start:x}-0*{end:x} : {re.escape(bdf)}$', iomem, re.M)):
            raise RuntimeError(f'{bdf} BAR {index} missing from host resource map, check TB bridge windows')


def preflight():
    keys = dict(line.split('=', 1) for line in
                (ROOT / 'board/qemu-q35/nvidia-launch-contract.txt').read_text().splitlines() if '=' in line)
    for name, path in [('qemu', Path('/usr/bin/qemu-system-x86_64')),
                       ('ovmf-code', VARS.with_name('OVMF_CODE.4m.fd')),
                       ('ovmf-pristine-vars', VARS)]:
        if digest(path) != keys[name + '-sha256']:
            raise RuntimeError(f'Unexpected {path}')
    state = vfio.preflight()
    vfio.require_reserved(state)
    iomem = Path('/proc/iomem').read_text()
    for bdf in (vfio.GPU, vfio.AUDIO):
        check_bars(bdf, (vfio.PCI / bdf / 'resource').read_text(), iomem)
    return dict(state, dma=vfio.dma_environment())


def game_share(root):
    import game
    mount = root / 'volume'
    mount.mkdir()
    # The privileged runner is single-use. The mount vanishes when QEMU and
    # its launcher exit, including if setup fails before the VM starts.
    os.unshare(os.CLONE_NEWNS)
    subprocess.run(['mount', '--make-rprivate', '/'], check=True)
    subprocess.run(['mount', '-t', 'ext4', '-o', 'ro,noload,nosuid,nodev,noexec',
                    game.PARTITION, mount], check=True)
    base = mount / game.GAME.relative_to('/')
    if base.resolve(strict=True) != base or not (base / 'bin/x64/Cyberpunk2077.exe').is_file():
        raise RuntimeError('Missing game installation on the fixture')
    return base


def command(out, socket, options, game_dir=None, ai_dir=None):
    args = vfio.base_arguments(out, socket)
    mode = getattr(options, 'game', None)
    diagnostic = f' a2000.{mode}=1' if mode in ('vram', MIXED, MULTIMON, ECOSYSTEM, *VENDOR_GAMES, *DLSS_GAMES, SCANOUT, BENCH_VRAM, PLAY, *R615_TESTS) else ''
    args[args.index('-m') + 1] = '8192'
    if game_dir:
        args[args.index('-m') + 1] = '16384'
        args.extend(['-virtfs', f'local,path={game_dir},security_model=none,mount_tag=game,readonly=on'])
    if ai_dir:
        args.extend(['-virtfs', f'local,path={ai_dir},security_model=none,mount_tag=ai,readonly=on'])
    # Init uses KERN_NOTICE via /dev/kmsg. The packaged reference kernel
    # defaults to level 4, and init can emit >10 markers within 5 seconds.
    level = 7 if options.driver.startswith('nova') else 6
    return args + [
        '-vga', 'none', '-kernel', str(out / 'vmlinuz'), '-initrd', str(out / 'initramfs.zst'),
        '-append', 'console=ttyS0,115200 earlycon=uart,io,0x3f8,115200 rdinit=/init panic=3 '
                   f'loglevel={level} printk.devkmsg=on '
                   f'a2000.driver={options.driver} a2000.seconds={options.seconds}{diagnostic}',
        '-device', 'virtio-keyboard-pci', '-device', 'virtio-mouse-pci',
        '-virtfs', f'local,path={out}/guest,security_model=mapped-xattr,mount_tag=evidence',
    ]


def validate_nova(serial, guest):
    if not all(marker in serial for marker in ('GA106 GSP 615.78.08 FB=',
            'GA106 R615 BooterLoad complete, GSP-RV active', 'GA106 R615 INIT complete static=')):
        raise RuntimeError('Missing signed GA106 615.78.08 boot and GSP INIT')
    render = (guest / 'render.log').read_text()
    if not re.search(r'A2000: PTIMER PASS delta=[1-9]\d*', render):
        raise RuntimeError('No advancing GA106 clock')
    if not all(marker in render for marker in (
            'A2000: GEM_MAP PASS shared=2 foreign=ENOENT closed=ENOENT',
            'A2000: TOPOLOGY PASS SM=86 ', 'A2000: LIBDRM PASS pci=', 'A2000: UAPI PASS')):
        raise RuntimeError('Nova render node UAPI not exercised')
    topology = re.search(r'GA106 displays supported=(0x[0-9a-f]+) connected=(0x[0-9a-f]+)', serial)
    if not topology:
        raise RuntimeError('Missing Nova display discovery')
    supported, connected = (int(value, 16) for value in topology.groups())
    sinks = re.findall(r'GA106 DRM sink (0x[0-9a-f]+) EDID ([0-9]+) bytes', serial)
    expected = {1 << n for n in range(32) if connected & (1 << n)}
    if (not supported or connected & ~supported or connected > 0xffffffff or
            len(sinks) != len(expected) or {int(key, 16) for key, _ in sinks} != expected or
            any(not 128 <= int(size) <= 2048 or int(size) % 128 for _, size in sinks)):
        raise RuntimeError('Nova Core and DRM sink inventory disagree')
    if ('A2000: PROBE PASS' not in serial or 'A2000: RENDER ' not in serial or
            'GSP successfully unloaded (615.78.08)' not in (guest / 'unload.log').read_text() or
            re.search(r'GA106 (?:RPC .*|.*release) failed', serial)):
        raise RuntimeError('Incomplete Nova probe')
    if ('GA106 CE bytes=4096 GET=1 fence=0xa2000001 verified' not in serial or
            re.search(r'GA106 CE .*failed', serial)):
        raise RuntimeError('Missing hardware copy and C56F retirement')
    return connected


def validate_scanout(serial, connected):
    if 'GA106 CE roundtrip bytes=65536 passes=256 GET=1 fence=0xa2000201 verified' not in serial:
        raise RuntimeError('Missing VRAM roundtrip across the C56F wrap')
    present = re.search(r'GA106 PRESENT display=(0x[0-9a-f]+) stamp=(\d+) hold=(\d+)s', serial)
    flips = re.search(r'GA106 FLIPS count=80 wraps=2 stamp=(\d+) GET=500\b', serial)
    disabled = re.search(r'GA106 DISABLED stamp=(\d+)', serial)
    frames = re.findall(r'GA106 BAR1 test image (\d+)x(\d+) at (0x[0-9a-f]+)', serial)
    samples = re.findall(r'GA106 VRAM rows=(\d+) bad_samples=0 physical_bad=0\b', serial)
    if (len(frames) != 2 or frames[0][:2] != frames[1][:2] or frames[0][2] == frames[1][2] or
            int(frames[0][1]) <= 0 or samples != [frames[0][1]] * 2 or
            serial.count('GA106 VRAM rows=') != 2 or 'GA106 mismatch' in serial):
        raise RuntimeError('VRAM readback did not match both test images')
    if (not present or not flips or not disabled or not present.start() < flips.start() < disabled.start() or
            int(present[1], 16) != connected or connected.bit_count() != 1 or
            not 0 < int(present[2]) < int(flips[1]) < int(disabled[1]) or not 1 <= int(present[3]) <= 300 or
            'GA106 C67D GET=100 completions=2' not in serial or
            'GA106 C67E assembly verified GET=276' not in serial or 'GA106 IMP approved' not in serial):
        raise RuntimeError('Incomplete Nova physical scanout cycle')


def validate_copies(log, sizes, *, isolation=False):
    # Direct copies consume one FIFO entry. NVK Wayland now uses the
    # graphics channel for each tiled copy and linear presentation blit.
    # A GR submission also consumes a kernel tail, but only one fence.
    def direct(size, get, chid, seq):
        return f'GEM_COPY bytes={size} GET={get} chid={chid} fence={0xa2000000 + seq:#x} direct=1'

    expected = [direct(size, get, 8, get) for get, size in enumerate(sizes, 2)]
    if isolation:
        for i in range(5):  # channel initialization, two copies and two blits
            expected.append(fr'GR EXEC pushes=1 ranges=[1-9]\d* GET={12+2*i} fence={0xa200000b+i:#x} verified.*')
        expected += [direct(65536, 21, 8, 16), direct(32768, 2, 16, 2),
                     direct(49152, 22, 8, 17), direct(16384, 3, 16, 3)]
    events = re.findall(r'GA106 ((?:GEM_COPY|GR EXEC) .*)', log)
    if len(events) != len(expected) or any(not re.fullmatch(pattern, line)
                                           for pattern, line in zip(expected, events)):
        raise RuntimeError('Missing or out-of-order COPY2 or GR completions on the render channel')


def validate_arcade(guest):
    events = [line.removeprefix('A2000: ARCADE ') for line in (guest / 'arcade.log').read_text().splitlines()
              if line.startswith('A2000: ARCADE ') and not line.startswith('A2000: ARCADE GOLD ')]
    if len(events) < 9:
        raise RuntimeError('Incomplete Tide Runner session')
    start = re.fullmatch(r'RUN frame=(\d+)', events[3])
    right = re.fullmatch(r'MOVE key=right from=384 x=(\d+) frame=(\d+)', events[4])
    left = re.fullmatch(r'MOVE key=left from=(\d+) x=(\d+) frame=(\d+)', events[6])
    end = re.fullmatch(r'EXIT frames=(\d+) score=\d+', events[-1])
    # A longer observation session can include additional turns and restarts.
    if (not re.fullmatch(r'DEVICE driver=NVK gpu=GA106 format=BGRA8_UNORM size=768x448 images=[1-9]\d*', events[0])
            or events[1:3] != ['READY x=384 y=342', 'KEY key=right'] or events[5] != 'KEY key=left'
            or events[-2] != 'KEY key=esc' or not (start and right and left and end)
            or not 0 < int(start[1]) <= int(right[2]) < int(left[3]) <= int(end[1])
            or not 400 <= int(right[1]) <= int(left[1]) <= 724 or not 44 <= int(left[2]) <= int(left[1]) - 16):
        raise RuntimeError('Missing NVK Tide Runner rendering, steering or exit')


def scanout_rgb(path):
    """Match the 16 by 12 XRGB grid sampled after KMS flip completion."""
    from PIL import Image
    with Image.open(path) as png:
        im = png.convert('RGB')
    digest = 0xcbf29ce484222325
    for row in range(12):
        y = im.height * (13 + row * 2) // 48
        for col in range(16):
            x = im.width * (17 + col * 2) // 64
            r, g, b = im.getpixel((x, y))
            digest = ((digest ^ (r << 16 | g << 8 | b)) * 0x100000001b3) & ((1 << 64) - 1)
    return f'{digest:016x}'


def validate_scanout_rgb(guest, second):
    before, after = (scanout_rgb(guest / f'game-{name}.png') for name in ('before', 'after'))
    first = None
    samples = re.findall(r'GA106 VRAM frame=(\d+) front=([01]) rgb=([0-9a-f]{16})', second)
    for frame, front, rgb in samples:
        if rgb == before:
            first = (int(frame), int(front))
        elif rgb == after and first and int(frame) > first[0] and (
                (int(frame) - first[0]) % 2 == (int(front) ^ first[1])):
            return
    raise RuntimeError(f'Game frames missing in post-flip VRAM samples ({before}, {after})')


def validate_images(guest, output):
    from PIL import Image, ImageChops

    def windows(node, name):
        if node.get('name') == name and node.get('visible'):
            yield node['rect']
        for field in ('nodes', 'floating_nodes'):
            for child in node.get(field, []):
                yield from windows(child, name)

    second = next((o for o in json.loads((guest / 'vulkan-outputs.json').read_text())
                   if o['name'] == output['name'] and o['active']), None)
    if not second or second['current_mode'] != output['current_mode']:
        raise RuntimeError('Sway Vulkan did not use the same physical output and mode')
    mode = output['current_mode']
    size = (mode['width'], mode['height'])
    views = list(windows(json.loads((guest / 'tree.json').read_text()), 'Nova / NVK transfer'))
    if len(views) != 1 or (views[0]['width'], views[0]['height']) != (640, 384):
        raise RuntimeError('Missing visible NVK swapchain window')
    rect = output['rect']
    x, y = (views[0][k] - rect[k] for k in ('x', 'y'))
    if x < 0 or y < 0 or x + 640 > rect['width'] or y + 384 > rect['height']:
        raise RuntimeError('NVK window clipped by the physical output')
    for name, circle, diamond, arrow in [('before', 160, 480, 348), ('after', 480, 160, 292)]:
        with Image.open(guest / f'{name}.png') as png:
            if png.size != size:
                raise RuntimeError('Invalid transfer capture dimensions')
            im = png.convert('RGB')
        sx, sy = im.width / rect['width'], im.height / rect['height']
        for dx, dy, color in [(8, 8, (16, 24, 32)), (631, 375, (16, 24, 32)),
                              (circle, 192, (255, 112, 48)), (diamond, 192, (32, 200, 224)),
                              (arrow, 192, (243, 251, 255))]:
            pixel = im.getpixel((int((x + dx) * sx), int((y + dy) * sy)))
            if pixel != color:
                raise RuntimeError(f'{name} NVK pixel {dx},{dy} is {pixel}, expected {color}')

    def captures(tree, name, frames):
        visible = list(windows(json.loads((guest / tree).read_text()), name))
        if len(visible) != 1:
            raise RuntimeError(f'Missing visible {name} window')
        view, bounds = visible[0], second['rect']
        x, y = (view[k] - bounds[k] for k in ('x', 'y'))
        w, h = view['width'], view['height']
        if not (0 <= x < x + w <= bounds['width'] and 0 <= y < y + h <= bounds['height']):
            raise RuntimeError(f'{name} clipped by the physical output')
        sx, sy = size[0] / bounds['width'], size[1] / bounds['height']
        box = (round(x * sx), round(y * sy), round((x + w) * sx), round((y + h) * sy))
        for frame in frames:
            with Image.open(guest / frame) as png:
                if png.size != size:
                    raise RuntimeError(f'Invalid {name} capture dimensions')
                yield png.crop(box).convert('RGB').resize((w, h), Image.Resampling.NEAREST)

    scenes = list(captures('cube-tree.json', 'vkcube', ('cube-a.png', 'cube-b.png')))
    delta = ImageChops.difference(*scenes).convert('L').histogram()
    if sum(delta[12:]) < scenes[0].width * scenes[0].height / 100:
        raise RuntimeError('No significant motion within the vkcube window')

    def windshield(im):
        if im.size != (768, 448):
            raise RuntimeError('Unexpected Tide Runner window size')
        # racer() shades the windshield blue. Picking up gold adds a brief
        # uniform flash of up to (79, 54, 8) without changing its shape.
        xs = []
        for y in range(336, 348):
            for x in range(768):
                r, g, b = im.getpixel((x, y))
                flash = (r - 5) / 79
                if 3 <= r <= 86 and abs(g - 135 - 54 * flash) <= 3 and abs(b - 189 - 8 * flash) <= 3:
                    xs.append(x)
        if len(xs) < 36 or max(xs) - min(xs) > 18:
            raise RuntimeError('Missing Tide Runner windshield')
        return sum(xs) / len(xs)

    before, after = map(windshield, captures('arcade-tree.json', 'Nova / Tide Runner',
                                             ('game-before.png', 'game-after.png')))
    if abs(before - 384) > 2 or after < 400:
        raise RuntimeError('Tide Runner boat did not move right on screen')


def continue_prompt(path):
    """Recognize the intro's skip prompt in the 720p game client, never a dialog."""
    from PIL import Image, ImageChops
    tree = json.loads(path.with_suffix('.json').read_text())
    if tree.get('app_id') != 'cyberpunk2077.exe' or not tree.get('visible'):
        return False
    with Image.open(path) as png:
        scale = png.width / tree['output_width']
        x, y, w, h = (round(tree['rect'][k] * scale) for k in ('x', 'y', 'width', 'height'))
        if not (1280 <= w <= 1312 and 720 <= h <= 790):
            return False
        # The red lower-right caption blinks. Skip unreadable samples,
        # including the introductory warnings, without sending a key.
        band = png.crop((x + w - 361, y + h - 107, x + w - 1, y + h - 32)).convert('RGB')
    red, green, _ = band.split()
    mask = ImageChops.subtract(red, green).point(lambda v: 0 if v >= 60 else 255).resize((1080, 225))
    # Feed only the bounded bitmap, drop privileges in the VFIO launcher.
    drop = dict(user='nobody', group='nobody', extra_groups=[]) if os.geteuid() == 0 else {}
    output = subprocess.run(['/usr/bin/tesseract', 'stdin', 'stdout', '-l', 'eng', '--psm', '6'],
                            input=b'P5 1080 225 255\n' + mask.tobytes(), capture_output=True,
                            check=True, timeout=4, env={'OMP_THREAD_LIMIT': '1'}, **drop)
    return bool(re.search(rb'\bPRESS\b[^\n]{1,14}\bTO CONTINUE\b', output.stdout))


def matched_captures(serial, guest, first):
    """Match captures against the surrounding KMS flips, excluding earlier windows."""
    samples = list(re.finditer(r'A2000: CYBERPUNK WINDOW sample=(\d+)', serial))
    frames = list(re.finditer(r'GA106 VRAM frame=(\d+) front=([01]) rgb=([0-9a-f]{16})', serial))
    for previous, sample in zip([None, *samples], samples):
        n = int(sample[1])
        if n < first:
            continue
        rgb = scanout_rgb(guest / f'cyber-{n}.png')
        # The flip notifier can arrive one refresh after the compositor
        # capture. Exclude every older window and allow two later flips.
        lower = previous.end() if previous else -1
        near = [f for f in frames if lower < f.start() < sample.end()]
        near += [f for f in frames if f.start() > sample.end()][:2]
        for f in reversed(near):
            if f[3] == rgb and int(f[1]) > 256:
                yield dict(sample=n, frame=int(f[1]), front=int(f[2]), rgb=rgb)
                break


def distinct_flip(before, after):
    delta = after['frame'] - before['frame']
    return (delta > 0 and before['rgb'] != after['rgb'] and
            delta % 2 == (before['front'] ^ after['front']))


def check_game_pixels(serial, guest, pressed):
    if pressed is None or 'CYBERPUNK BENCHMARK FINISHED' in serial:
        raise RuntimeError('No verified Cyberpunk intro input')
    matches = matched_captures(serial, guest, pressed)
    before = next(matches, None)
    if before and before['sample'] == pressed:
        for after in matches:
            if after['sample'] >= pressed + 4 and distinct_flip(before, after):
                return dict(before=before, after=after)
    raise RuntimeError('Cyberpunk captures do not match distinct retired A2000 scanout buffers')


def check_benchmark_pixels(serial, guest):
    # Use the final portion of the run so that startup videos cannot qualify.
    window, finished, _ = serial.partition('A2000: CYBERPUNK BENCHMARK FINISHED')
    samples = re.findall(r'A2000: CYBERPUNK WINDOW sample=(\d+)', window)
    if finished and samples:
        last = int(samples[-1])
        matches = list(matched_captures(window, guest, last - 30))
        if (len(matches) >= 2 and matches[-1]['sample'] >= last - 10 and
                all(distinct_flip(a, b) for a, b in zip(matches, matches[1:]))):
            return matches
    raise RuntimeError('Missing late Cyberpunk benchmark frames in retired A2000 buffers')


def module_names(guest):
    return {line.split()[0] for line in (guest / 'modules.log').read_text().splitlines() if line.strip()}


def validate_nova_rm(guest):
    modules = module_names(guest)
    if not {'nova_core', 'nova_drm'} <= modules or any(
            name in ('nvidia', 'nouveau') or name.startswith('nvidia_') for name in modules):
        raise RuntimeError('Unexpected kernel stack for R615 on Nova')
    if 'A2000: R615 PRIME PASS shared=2 closed=unknown' not in (guest / 'render.log').read_text():
        raise RuntimeError('Missing cross-file PRIME verification')


def validate_vendor_stack(guest):
    validate_nova_rm(guest)
    if not re.search(r'driverVersion\s*=\s*615\.78\.8\.0\b', (guest / 'vulkaninfo.log').read_text()):
        raise RuntimeError('Wrong Vulkan ICD revision')
    devices = {line.split()[-1] for line in (guest / 'game-rm.log').read_text().splitlines() if line.strip()}
    if not {'/dev/nvidia0', '/dev/nvidiactl'} <= devices:
        raise RuntimeError('Missing game RM device descriptors')


def validate_game_scanout(serial, *, scanout=False, vendor=False):
    # A compositor screenshot can keep changing after GR or scanout stalls.
    # Require independent hardware progress while the actual game is visible.
    _, visible, tail = serial.partition('A2000: CYBERPUNK WINDOW sample=')
    stage = 'SCANOUT' if scanout else 'BENCHMARK'
    window, finished, shutdown = tail.partition(f'A2000: CYBERPUNK {stage} FINISHED')
    if vendor:
        # The ICD writes USERD directly. Nova's NVK EXEC ioctl isn't involved.
        # A channel may live through the last frame. Require changing GP_GET
        # on the game's own FIFO, followed by a drained channel at teardown.
        client = re.search(r'A2000: CYBERPUNK R615 RM client verified pid=(\d+)', window)
        samples = {}
        for pid, chid, fifo, gp in re.findall(
                r'GA106 R615 GR pid=(\d+) chid=(\d+) fifo=(0x[0-9a-f]+) gp=(0x[0-9a-f]+)', window):
            if client and client[1] == pid:
                samples.setdefault((chid, fifo), set()).add(int(gp, 16) & 0xffffffff)
        graphics = False
        for chid, fifo, raw in re.findall(
                r'GA106 R615 retire chid=(\d+) token=0x[0-9a-f]+ engine=1 fifo=(0x[0-9a-f]+) cursors=Ok\(([0-9a-f]+)\)',
                shutdown.partition('GA106 DISABLED')[0]):
            cursor = int(raw, 16)
            if (len(samples.get((chid, fifo), ())) >= 2 and cursor
                    and cursor >> 32 == (cursor & 0xffffffff)):
                graphics = True
                break
    else:
        graphics = re.search(r'GA106 GR EXEC .*fence=0x[0-9a-f]+ verified', window)
    frames = [tuple(map(int, sample)) for sample in re.findall(
        r'GA106 KMS frame=(\d+) stamp=(\d+) uploaded_bytes=(\d+)', window)]
    direct_scanout = bool(re.search(r'GA106 DIRECT KMS head=0 frame=\d+ handle=0x[0-9a-f]+ tiled=', serial))
    disabled = re.search(r'GA106 DISABLED stamp=(\d+)', shutdown)
    if (not visible or not finished or 'GA106 DISABLED' in window or len(frames) < 2
            or not disabled or int(disabled[1]) <= frames[-1][1]
            or any(a >= b or t >= u or x > y for (a, t, x), (b, u, y) in zip(frames, frames[1:]))
            or (not direct_scanout and frames[0][2] >= frames[-1][2])
            or not graphics
            or re.search(r'MMU_FAULT_QUEUED|RC_TRIGGERED', serial)):
        raise RuntimeError('No verified Nova graphics, KMS uploads and clean disable during Cyberpunk')


def validate_cyberpunk(guest, driver='nova-kms', *, dlss=False):
    from PIL import Image, ImageChops
    log = (guest / 'game.log').read_text()
    gpu = 'NVIDIA RTX A2000 (NVK GA106)'
    if driver == 'nvidia':
        gpu = 'NVIDIA RTX A2000'
        vk = (guest / 'vulkaninfo.log').read_text()
        if ('DRIVER_ID_NVIDIA_PROPRIETARY' not in vk or '0x2531' not in vk
                or 'NVK GA106' in log):
            raise RuntimeError('Missing NVIDIA Vulkan ICD on RTX A2000')
    if ('A2000: GAME EXEC' not in log or gpu not in log or
            'vkd3d-proton:d3d12_device_caps_init_shader_model' not in log or
            'A2000: GAME EXIT status=0' not in log or re.search(r'Nova EXEC .* failed|res -4|vr -4', log)):
        raise RuntimeError('Cyberpunk Vulkan/D3D12 startup failed')
    if dlss:
        if ('1280x720 DLSS Auto RT off' not in log or 'nvapi64.dll' not in log or '_nvngx.dll' not in log
                or 'NvAPI_D3D12_CreateCubinComputeShaderExV2: OK' not in log
                or 'NvAPI_D3D12_LaunchCubinShader: OK' not in log):
            raise RuntimeError('Missing DLSS / NVAPI / NGX CUBIN launch in game.log')
    frames = []
    for path in guest.glob('cyber-*.png'):
        tree = json.loads(path.with_suffix('.json').read_text())
        rect = tree['rect']
        with Image.open(path) as png:
            if tree.get('app_id') != 'cyberpunk2077.exe' or not tree.get('visible'):
                continue
            scale = png.width / tree['output_width']
            x, y, w, h = (rect[k] for k in ('x', 'y', 'width', 'height'))
            # Ignore title bar, compositor borders, and the task bar.
            box = tuple(round(v * scale) for v in (x + 12, y + 36, x + w - 12, y + h - 12))
            frame = png.crop(box).convert('L').resize((320, 180))
            if sum(frame.histogram()[32:]) > 2000 and len(frame.getcolors()) > 32:
                frames.append(frame)
    if not frames or not any(sum(ImageChops.difference(frames[0], f).histogram()[12:]) > 500
                             for f in frames[1:]):
        raise RuntimeError('No changing rendered Cyberpunk scene in the Wayland captures')


def validate_zcull(serial, *, vendor=False, cycles=1):
    geometry = re.search(r'GA106 ZCULL geometry \[([0-9, ]+)\]', serial)
    words = [int(x) for x in geometry[1].split(',')] if geometry else []
    if len(words) != 12 or not 1 <= words[7] <= 16 or not all(words[i] for i in (2, 3, 8, 9, 10, 11)):
        raise RuntimeError('Missing or invalid GR0 ZCULL geometry')
    channels = re.findall(r'GA106 GR ZCULL bound chid=(\d+) bytes=(\d+)', serial)
    size = str((words[10] + 4095) & ~4095)
    consumed = f'Nova NVK ZCULL regions={words[7]} aliquots={words[3]} save={words[10]}'
    unique_chids = {c[0] for c in channels}
    if (len(unique_chids) < 2 or len(channels) != len(unique_chids) * cycles
            or not {('8', size), ('16', size)} <= set(channels)
            or any(b != size for _, b in channels)
            or (not vendor and consumed not in serial.splitlines())):
        raise RuntimeError('Missing ZCULL binding or mismatched NVK geometry')


def validate_pixman(serial, guest, state, output):
    card = re.search(r'A2000: DRM (card\d+) driver=nova-kms pci=(\S+)', serial)
    if (not card or f'/{card[2]}/drm/renderD' not in serial or
            f'A2000: CONNECTOR /sys/class/drm/{card[1]}-{output}/status connected' not in serial or
            'allocated by = sway' not in state):
        raise RuntimeError('Missing physical Nova KMS framebuffer')
    # printk and ttyS0 writes can interleave within a line. Keep each
    # producer's own log and check the independent pre-Sway snapshots.
    probe = (guest / 'probe.log').read_text()
    render = (guest / 'render.log').read_text()
    if 'A2000: GEM_COPY PASS pairs=2 copies=8 max=131072 rejected=15' not in render.splitlines():
        raise RuntimeError('Missing synchronous GEM_COPY verification before Sway')
    if ('GA106 MEMSYS raw64k=true' in probe
            and 'A2000: RAW VRAM PASS kinds=6 page=65536 export=EINVAL' not in render.splitlines()):
        raise RuntimeError('Missing raw VRAM kind and CPU export checks')
    if 'A2000: BAR1 PASS size=69632 lifetime=VMA' not in render.splitlines():
        raise RuntimeError('Missing CPU-visible VRAM lifetime verification before Sway')
    device = re.search(r'A2000: LIBDRM PASS pci=(\S+) id=10de:2531 render=(\d+:\d+)', render)
    if not device or device[1] != card[2]:
        raise RuntimeError('libdrm and Nova KMS PCI mismatch')
    vulkan = (guest / 'vulkan.log').read_text()
    wayland = (guest / 'wayland.log').read_text()
    isolation = (guest / 'isolation.log').read_text()
    compute = (guest / 'compute.log').read_text()
    for client in (vulkan, wayland, isolation, compute):
        nvk = re.search(r'A2000: NVK ENUM PASS pci=(\S+) render=(\d+:\d+) driver=NVK device=[^\n]*RTX A2000', client)
        if not nvk or nvk.groups() != device.groups():
            raise RuntimeError('NVK did not enumerate the active Nova render node')
    if any('A2000: NVK DEVICE PASS family=1' not in client.splitlines() for client in (vulkan, wayland)):
        raise RuntimeError('NVK did not open the dedicated transfer queue')
    if ('A2000: NVK ISOLATION PASS devices=2 family=1 copies=4 order=ABAB '
            'timeline=4294967298,8589934594' not in isolation.splitlines()):
        raise RuntimeError('Missing NVK device isolation and 64-bit timeline verification')
    if 'A2000: NVK COPY PASS bytes=131072 family=1 src=4092 dst=8196' not in vulkan.splitlines():
        raise RuntimeError('Missing NVK device copy verification')
    if ([line for line in wayland.splitlines() if line.startswith('A2000: NVK PRESENT')] !=
            ['A2000: NVK PRESENT frame=1', 'A2000: NVK PRESENT frame=2'] or
            'A2000: NVK WAYLAND PASS frames=2 size=640x384' not in wayland.splitlines()):
        raise RuntimeError('Incomplete NVK Wayland presentation')
    sizes = [131072, 131072, 4, 4, 4104, 4104, 4096, 4096, 131072]
    validate_copies(probe, sizes)
    sway = (guest / 'sway.log').read_text()
    if (f'Initializing DRM backend for /dev/dri/{card[1]} (nova-drm)' not in sway or
            'Creating pixman renderer' not in sway):
        raise RuntimeError('Missing Sway Nova DRM backend or Pixman renderer')
    log = (guest / 'dmesg.log').read_text()
    copies = (guest / 'copies.log').read_text()
    dispatch = (guest / 'dispatch.log').read_text()
    if not log.startswith(dispatch) or not dispatch.startswith(copies):
        raise RuntimeError('Discontinuous Nova execution log')
    gr = r'GA106 GR EXEC pushes=[1-9]\d* ranges=[1-9]\d* GET=\d+ fence=0xa2[0-9a-f]{6} verified'
    if ('A2000: NVK DEVICE PASS family=0' not in compute.splitlines() or
            'A2000: NVK QUEUES PASS family=0 wait=1 signal=0 point=4294967297' not in compute.splitlines() or
            'A2000: NVK chained compute PASS submissions=33' not in compute.splitlines() or
            'A2000: NVK COMPUTE PASS family=0 groups=64 local=64 words=4096 guard=4096'
            not in compute.splitlines() or not re.search(gr, dispatch[len(copies):])):
        raise RuntimeError('Missing NVK compute results or hardware completion')
    sessions = re.split(r'GA106 DISABLED stamp=(\d+)', log)
    if len(sessions) != 5 or re.search(r'GA106 (?:primary|CRTC|RM release).*failed', log):
        raise RuntimeError('Nova KMS commit or disable failed')
    first, blank, second, final, teardown = sessions
    if not first.startswith(dispatch):
        raise RuntimeError('Premature KMS disable')
    offscreen = first[len(dispatch):]
    video = (guest / 'video.log').read_text().splitlines()
    if (f'A2000: NVK VIDEO DEVICE pci={device[1]} render={device[2]} driver=NVK graphics=0 video=2'
            not in video or 'A2000: NVK VIDEO PASS codec=h264 profile=baseline size=128x128 '
            'format=NV12 bytes=24576 y=81 u=90 v=240' not in video or not re.search(
                r'GA106 NVDEC EXEC pushes=[1-9]\d* ranges=[1-9]\d* GET=\d+ chid=\d+ fence=0x[0-9a-f]+ verified',
                offscreen)):
        raise RuntimeError('Missing H.264 pixel verification or NVDEC completion')
    graphics = (guest / 'graphics.log').read_text().splitlines()
    if (f'A2000: NVK GRAPHICS DEVICE pci={device[1]} render={device[2]} driver=NVK family=0' not in graphics
            or ('A2000: RAW VRAM PASS kinds=6 page=65536 export=EINVAL' in render.splitlines()
                and 'Nova raw image index=0 kind=8 size=65536' not in graphics)
            or 'A2000: NVK GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror' not in graphics
            or 'A2000: NVK GRAPHICS PASS frames=60' not in serial.splitlines()
            or 'NVIDIA RTX A2000 (NVK GA106)' not in (guest / 'vkcube.log').read_text()
            or not re.search(gr, offscreen)):
        raise RuntimeError('Missing NVK graphics completion or pixel verification')
    validate_copies(copies, sizes, isolation=True)
    frame = r'GA106 KMS frame=(\d+) stamp=(\d+)'
    frames = re.findall(frame, first)
    size = re.search(r'\bsize\[0\]=(\d+)x(\d+)', state)
    pitch = re.search(r'\bpitch\[0\]=(\d+)', state)
    uploads = re.findall(r'GA106 CE upload bytes=(\d+) GET=(\d+) target=(\d+)', log)
    if not size or not pitch or int(pitch[1]) < int(size[1]) * 4:
        raise RuntimeError('Missing scanout size or stride')
    frame_bytes = int(pitch[1]) * int(size[2])
    # BAR1 allocation clears also use the display CE before the first
    # frame. Validate the first pair relative to its actual FIFO position.
    start = int(uploads[0][1]) if uploads else -1
    if not 0 < frame_bytes <= 16 << 20 or not 0 <= start < 512 or uploads[:2] != [
            (str(frame_bytes), str(start), '0'), (str(frame_bytes), str((start + 1) % 512), '1')]:
        raise RuntimeError('Missing alternating full-frame C7B5 transfers')
    if (len(frames) < 2 or [f[0] for f in frames[:2]] != ['1', '2'] or
            not 0 < int(frames[0][1]) < int(frames[1][1]) <= int(frames[-1][1]) < int(blank)):
        raise RuntimeError('Missing two completed Nova KMS frames')

    compositor = (guest / 'compositor.log').read_text()
    scanout = (guest / 'composition-state.txt').read_text()
    if (f'Initializing DRM backend for /dev/dri/{card[1]} (nova-drm)' not in compositor or
            'Found matching Vulkan physical device: NVIDIA RTX A2000 (NVK GA106)' not in compositor or
            f'vulkan create_render_buffer: XR24, {size[1]}x{size[2]}' not in compositor or
            'allocated by = sway' not in scanout or not re.search(r'\bactive=1\b', scanout) or
            size[0] not in scanout):
        raise RuntimeError('Missing Sway Vulkan composition on Nova KMS')
    flips = re.findall(frame, second)
    if (not re.search(gr, second) or not flips or re.search(frame, teardown)
            or not int(blank) < int(flips[0][1]) <= int(flips[-1][1]) < int(final)):
        raise RuntimeError('Missing GR rendering or timed KMS presentation in the Vulkan session')
    validate_arcade(guest)
    validate_scanout_rgb(guest, second)


def validate_vram(guest):
    log = (guest / 'vram.log').read_text()
    lines = [line for line in log.splitlines() if line.startswith('VRAM_RESULT ')]
    if len(lines) != 1 or 'VRAM_ERROR' in log:
        raise RuntimeError('Missing unique VRAM result')
    fields = dict(pair.split('=', 1) for pair in lines[0].split()[1:])
    if fields.pop('status') != 'PASS':
        raise RuntimeError('VRAM verification failed')
    data = {k: int(v) for k, v in fields.items()}
    if (data['device'] != 0 or data['mismatches'] or data['unstable'] or
            data['patterns'] < 3 or data['reads'] < 2 or data['blocks'] < 1 or
            not 3 << 30 <= data['tested_bytes'] <= data['free_bytes'] <= data['total_bytes'] or
            data['tested_bytes'] * 5 < data['free_bytes'] * 4 or data['elapsed_ms'] <= 0):
        raise RuntimeError('Insufficient coverage or errors in VRAM test')
    return data


def validate_cuda(driver, serial, guest):
    if (driver not in ('nvidia', 'nova-kms') or 'A2000: CUDA VERIFIED' not in serial or
            f'driver={driver} pci=0000:01:00.0' not in serial or 'A2000: READY' in serial or
            'A2000: CYBERPUNK' in serial):
        raise RuntimeError('Incomplete CUDA diagnostic')
    if driver == 'nova-kms':
        validate_nova(serial, guest)
        validate_nova_rm(guest)
    else:
        modules = module_names(guest)
        if not {'nvidia', 'nvidia_uvm', 'nvidia_drm'} <= modules or modules & {'nouveau', 'nova_core', 'nova_drm'}:
            raise RuntimeError('Unexpected kernel stack for NVIDIA CUDA reference')
    log = (guest / 'cuda.log').read_text()
    devices = [line for line in log.splitlines() if line.startswith('CUDA_DEVICE ')]
    steps = [line.removeprefix('CUDA_STEP name=') for line in log.splitlines() if line.startswith('CUDA_STEP ')]
    results = [line for line in log.splitlines() if line.startswith('CUDA_RESULT ')]
    if (len(devices) != 1 or not re.fullmatch(r'CUDA_DEVICE device=0 pci=0000:01:00\.0 name=NVIDIA RTX A2000\b.*', devices[0])
            or steps != 'init context module upload launch sync download verify release'.split()
            or 'CUDA_ERROR' in log or len(results) != 1):
        raise RuntimeError('Missing A2000 CUDA execution or readback')
    fields = dict(pair.split('=', 1) for pair in results[0].split()[1:])
    if fields != dict(status='PASS', device='0', kernel='mirror_square', elements='65539',
                      guard_words='253', mismatches='0'):
        raise RuntimeError('CUDA kernel verification failed')
    return fields


def validate_icd(driver, serial, guest, *, draw=False):
    log = (guest / 'icd.log').read_text()
    trace = (guest / 'icd-trace.log').read_text()
    nodes = (guest / 'icd-nodes.log').read_text()
    if (driver not in ('nvidia', 'nova-kms') or 'A2000: ICD VERIFIED' not in serial
            or 'A2000: CYBERPUNK' in serial or 'A2000: READY' in serial
            or not all(re.search(rf'^\s*{key}\s*=\s*{value}\s*$', log, re.M)
                       for key, value in (('driverID', 'DRIVER_ID_NVIDIA_PROPRIETARY'),
                                         ('deviceID', '0x2531'), ('driverVersion', r'615\.78\.8\.0'),
                                         ('deviceName', 'NVIDIA RTX A2000')))
            or not all(name in trace and name in nodes for name in ('nvidiactl', 'nvidia0'))
            or not re.search(r'ioctl\(\d+</dev/nvidiactl', trace)):
        raise RuntimeError('Missing NVIDIA ICD, A2000 or RM device trace')
    if draw:
        for stage in ('TRIANGLE', 'TEXTURE'):
            if f'A2000: NVIDIA {stage} PASS inside=1152 outside=2944' not in log.splitlines():
                raise RuntimeError(f'Missing NVIDIA ICD readback for {stage}')
        for record in ('DEVICE pci=0000:01:00.0 driver=NVIDIA family=0',
                       'PASS draws=2 size=64x64 pixels=8192 texture=mirror'):
            if f'A2000: NVIDIA GRAPHICS {record}' not in log.splitlines():
                raise RuntimeError(f'Missing NVIDIA ICD graphics {record}')
    if driver == 'nova-kms':
        validate_nova(serial, guest)
        if re.search(r'^\s*\d+\s+nvidia-frontend\s*$', nodes, re.M):
            raise RuntimeError('NVIDIA kernel driver present in Nova guest')


def validate_mixed(serial, guest, output):
    from PIL import Image, ImageChops
    validate_nova_rm(guest)
    if (not all(marker in serial for marker in (
            'A2000: MIXED ENUM PASS users=2 icds=2',
            'A2000: MIXED CONCURRENT PASS jobs=11 users=2',
            'A2000: MIXED REVERSE COMPOSITE PASS',
            'A2000: MIXED VERIFIED'))
            or re.search(r'MMU_FAULT_QUEUED|RC_TRIGGERED', serial)):
        raise RuntimeError('Incomplete mixed multi-ICD/multi-user session')
    for log in ('mixed-vk-r615-u1.log', 'mixed-vk-r615-u2.log'):
        text = (guest / log).read_text()
        if 'DRIVER_ID_NVIDIA_PROPRIETARY' not in text or '615.78.8.0' not in text or '0x2531' not in text:
            raise RuntimeError(f'Missing R615 enumeration in {log}')
    for log in ('mixed-vk-nvk-u1.log', 'mixed-vk-nvk-u2.log'):
        text = (guest / log).read_text()
        if not re.search(r'driverName.*NVK|DRIVER_ID_MESA_NVK', text, re.I) or '0x2531' not in text:
            raise RuntimeError(f'Missing NVK enumeration in {log}')
    if 'Found matching Vulkan physical device: NVIDIA RTX A2000' not in (guest / 'sway.log').read_text():
        raise RuntimeError('Missing R615 Sway compositor')
    if 'Found matching Vulkan physical device: NVIDIA RTX A2000 (NVK GA106)' not in (guest / 'sway-nvk.log').read_text():
        raise RuntimeError('Missing NVK Sway compositor')
    if 'NVIDIA RTX A2000 (NVK GA106)' not in (guest / 'mixed-cube-nvk.log').read_text():
        raise RuntimeError('Missing NVK vkcube on R615 Sway')
    r615_cube = (guest / 'mixed-cube-r615.log').read_text()
    if 'NVIDIA RTX A2000' not in r615_cube or 'NVK GA106' in r615_cube:
        raise RuntimeError('Missing R615 vkcube on R615 Sway')
    rev_cube = (guest / 'mixed-r615-on-nvk.log').read_text()
    if 'NVIDIA RTX A2000' not in rev_cube or 'NVK GA106' in rev_cube:
        raise RuntimeError('Missing R615 vkcube on NVK Sway')
    for log in ('mixed-nvk-gfx-u1.log', 'mixed-nvk-gfx-u2.log'):
        if 'A2000: NVK GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror' not in (guest / log).read_text().splitlines():
            raise RuntimeError(f'Missing NVK graphics verification in {log}')
    for log in ('mixed-nvk-comp-u1.log', 'mixed-nvk-comp-u2.log'):
        if 'A2000: NVK COMPUTE PASS family=0 groups=64 local=64 words=4096 guard=4096' not in (guest / log).read_text().splitlines():
            raise RuntimeError(f'Missing NVK compute verification in {log}')
    if ('A2000: NVK VIDEO PASS codec=h264 profile=baseline size=128x128 format=NV12 bytes=24576 y=81 u=90 v=240'
            not in (guest / 'mixed-nvk-video-u2.log').read_text().splitlines()):
        raise RuntimeError('Missing concurrent NVK Vulkan Video verification')
    for log in ('mixed-r615-gfx-u1.log', 'mixed-r615-gfx-u2.log'):
        if 'A2000: NVIDIA GRAPHICS PASS draws=2 size=64x64 pixels=8192 texture=mirror' not in (guest / log).read_text().splitlines():
            raise RuntimeError(f'Missing concurrent R615 graphics verification in {log}')
    for log in ('mixed-cuda-u1.log', 'mixed-cuda-u2.log'):
        if ('CUDA_RESULT status=PASS device=0 kernel=mirror_square elements=65539 guard_words=253 mismatches=0'
                not in (guest / log).read_text().splitlines()):
            raise RuntimeError(f'Missing concurrent CUDA verification in {log}')
    # dmesg's 128 KiB ring buffer can wrap under 11 concurrent jobs; serial.log
    # captures the complete boot-to-poweroff kernel stream without truncation.
    if len(re.findall(r'GA106 DISABLED stamp=(\d+)', serial)) != 2:
        raise RuntimeError('Expected two clean KMS disables for R615 Sway and NVK Sway')
    if (not re.search(r'GA106 GR EXEC pushes=[1-9]\d* ranges=[1-9]\d* GET=\d+ fence=0xa2[0-9a-f]{6} verified', serial)
            or not re.search(r'GA106 NVDEC EXEC pushes=[1-9]\d* ranges=[1-9]\d* GET=\d+ chid=\d+ fence=0x[0-9a-f]+ verified', serial)):
        raise RuntimeError('Missing Nova GR or NVDEC hardware completion during mixed run')
    for first, second in (('mixed-a.png', 'mixed-b.png'), ('nvk-r615-a.png', 'nvk-r615-b.png')):
        with Image.open(guest / first) as a, Image.open(guest / second) as b:
            delta = ImageChops.difference(a.convert('RGB'), b.convert('RGB')).convert('L').histogram()
            if sum(delta[12:]) < 200:
                raise RuntimeError(f'No visible Wayland motion between {first} and {second}')
    return dict(status='PASS', output=output, users=2, concurrent_jobs=11,
                nvk_clients=6, r615_graphics=2, r615_cuda=2, reverse_composite=True)


def guest_markers(text):
    # Strip only printk's time prefix on an init marker. Leave kernel
    # timestamps intact for frame matching and preserve raw serial.log.
    return re.sub(r'^\[ *\d+\.\d+\] (?=A2000: )', '', text, flags=re.M)


def validate_cuda_ai(driver, serial, guest):
    if (driver not in ('nvidia', 'nova-kms') or 'A2000: CUDA AI VERIFIED' not in serial
            or 'A2000: CUDA FULL SUITE PASS' not in serial
            or 'A2000: CUDA MULTIUSER AI PASS' not in serial
            or f'driver={driver} pci=0000:01:00.0' not in serial):
        raise RuntimeError('Incomplete CUDA AI diagnostic')
    if driver == 'nova-kms':
        validate_nova(serial, guest)
        validate_nova_rm(guest)
        m_hmm = re.search(r'hmm_mig_gpu=(\d+)\s+hmm_mig_cpu=(\d+)', (guest / 'dmesg.log').read_text())
        if not m_hmm or int(m_hmm[1]) < 16 or int(m_hmm[2]) < 16:
            raise RuntimeError(f'Missing anonymous HMM DEVICE_PRIVATE VRAM migration counters (got {m_hmm.groups() if m_hmm else None})')
    else:
        modules = module_names(guest)
        if not {'nvidia', 'nvidia_uvm', 'nvidia_drm'} <= modules or modules & {'nouveau', 'nova_core', 'nova_drm'}:
            raise RuntimeError('Unexpected kernel stack for NVIDIA CUDA AI reference')
    if 'CUDA_RESULT status=PASS device=0 kernel=mirror_square elements=65539 guard_words=253 mismatches=0' not in (guest / 'cuda.log').read_text().splitlines():
        raise RuntimeError('CUDA Driver API baseline failed')
    full = (guest / 'cuda-full.log').read_text()
    full_lines = full.splitlines()
    if ('CUDA_FULL_RESULT status=PASS tests=12' not in full_lines
            or 'CUDA_FULL_IPC_VMM_FD status=PASS bytes=2097152' not in full_lines
            or 'CUDA_FULL_MANAGED status=PASS bytes=262144' not in full_lines
            or 'CUDA_FULL_HMM_PAGEABLE status=PASS bytes=65536 pageable=1' not in full_lines
            or 'CUDA_FULL_ERROR' in full):
        raise RuntimeError('CUDA full suite failed')
    out_graph = (guest / 'llm-graph.out').read_text().strip()
    out_nograph = (guest / 'llm-nograph.out').read_text().strip()
    out_u2 = (guest / 'llm-u2.out').read_text().strip()
    log_graph = (guest / 'llm-graph.log').read_text()
    if 'Paris' not in out_graph or out_graph != out_nograph or out_graph != out_u2 or 'CUDA0' not in log_graph:
        raise RuntimeError(f'Unexpected LLM CUDA output or GPU offload: {out_graph!r}')
    m_eval = re.search(r'(?<!prompt )eval time\s*=.*?,\s*([0-9.]+)\s+tokens per second\)', log_graph)
    return dict(status='PASS', full_suite_tests=12, multiuser_concurrent=True,
                llm_model='SmolLM2-135M-Instruct-Q4_K_M',
                llm_tokens_per_sec=float(m_eval[1]) if m_eval else None,
                llm_output_sha256=hashlib.sha256(out_graph.encode()).hexdigest(),
                llm_output_preview=out_graph[:120])


def validate_multimon(serial, guest):
    log = (guest / 'dmesg.log').read_text()
    if ('A2000: MULTIMON VERIFIED' not in serial
            or 'A2000: MULTIMON CURSOR PASS' not in serial
            or 'A2000: MULTIMON DPMS ' not in serial
            or 'A2000: MULTIMON REPROBE PASS' not in serial
            or 'A2000: MULTIMON PM_SUSPEND devices PASS' not in serial
            or 'A2000: MULTIMON PM_SUSPEND platform PASS' not in serial
            or 'A2000: MULTIMON S3_VRAM PASS' not in serial
            or 'A2000: MULTIMON FBDEV PASS' not in serial
            or 'A2000: MULTIMON VRR_HDR_10BIT PASS' not in serial
            or 'GA106 HPD notifications armed' not in log
            or 'GA106 KMS multi-head ready' not in log
            or 'GA106 HW CURSOR enabled' not in log
            or 'GA106 AUDIO ELD head=0' not in log
            or 'GA106 PM S3 VRAM saved leases=' not in log
            or 'GA106 PM S3 VRAM restored leases=' not in log
            or 'GA106 HEAD ATTRS head=' not in log
            or 'GA106 PM suspend complete (GSP unloaded)' not in log
            or 'GA106 PM resume complete (GSP + Display + CE restored)' not in log):
        raise RuntimeError('Incomplete multi-monitor / cursor / audio / PM / VRR / HDR verification')
    initial = json.loads((guest / 'multimon-initial.json').read_text())
    active = [o for o in initial if o.get('active') and o.get('current_mode', {}).get('width', 0) > 0]
    if len(active) < 2:
        raise RuntimeError(f'Expected >=2 active monitors, got {len(active)}')
    for name in ('multimon-out0.png', 'multimon-out1.png', 'multimon-dpms-after.png',
                 'multimon-pm-devices-out0.png', 'multimon-pm-devices-out1.png',
                 'multimon-pm-platform-out0.png', 'multimon-pm-platform-out1.png'):
        p = guest / name
        if not p.exists() or p.stat().st_size == 0:
            raise RuntimeError(f'Missing capture {name}')
    if 'GA106 KMS head=1 frame=' not in log or 'GA106 KMS frame=' not in log:
        raise RuntimeError('Missing frame completion on both head 0 and head 1')
    if 'GA106 HW CURSOR enabled' not in log:
        raise RuntimeError('Hardware cursor plane was not enabled on GA106')
    sway_log = (guest / 'sway.log').read_text() if (guest / 'sway.log').exists() else ''
    if 'Hardware cursor not supported' in sway_log:
        raise RuntimeError('Sway fell back to software cursor')
    return {
        'active_outputs': [
            {'name': o['name'], 'mode': o['current_mode'], 'modes': len(o.get('modes', []))}
            for o in active
        ],
        'modeset_tested': 'MULTIMON MODESET ' in serial and 'PASS' in serial,
        'dpms_tested': True,
        'hw_cursor_tested': True,
        'audio_eld_events': len(re.findall(r'GA106 AUDIO ELD ', log)),
        'hpd_armed': True,
    }


def validate_ecosystem(serial, guest):
    required = (
        'A2000: ECOSYSTEM NVENC H264 PASS',
        'A2000: ECOSYSTEM NVENC HEVC PASS',
        'A2000: ECOSYSTEM NVDEC H264 PASS frames=30',
        'A2000: ECOSYSTEM NVDEC HEVC PASS frames=30',
        'A2000: ECOSYSTEM VFX_PIPELINE PASS frames=30 filter=bilateral_cuda+scale_cuda zero_copy=true',
        'A2000: ECOSYSTEM ZINK INFO r615 PASS',
        'A2000: ECOSYSTEM ZINK GLXGEARS r615 PASS',
        'A2000: ECOSYSTEM ZINK INFO nvk PASS',
        'A2000: ECOSYSTEM ZINK GLXGEARS nvk PASS',
        'A2000: ECOSYSTEM TDR_RECOVERY PASS words=65536',
        'A2000: ECOSYSTEM DESKTOP_CAPTURE_STRESS PASS ',
        'A2000: ECOSYSTEM PRIME_VGEM PASS bytes=65536 words=16384',
        'A2000: ECOSYSTEM HWMON PASS ',
        'A2000: ECOSYSTEM RUNTIME_PM PASS autosuspend_delay_ms=5000',
        'A2000: ECOSYSTEM NVIDIA_SMI PASS ',
        'A2000: ECOSYSTEM VERIFIED',
    )
    missing = [m for m in required if m not in serial]
    if missing:
        raise RuntimeError(f'Incomplete ecosystem verification: missing {missing}')
    tdr_png = guest / 'tdr-after.png'
    if not tdr_png.exists() or not tdr_png.read_bytes().startswith(b'\x89PNG\r\n\x1a\n'):
        raise RuntimeError('Missing post-TDR Sway capture tdr-after.png')
    # dmesg's ring buffer can wrap after desktop capture + VFX + NVENC/NVDEC;
    # serial.log and tdr-dmesg.log (captured immediately post-TDR) are untruncated.
    if 'GA106 R615 TDR channel reset ' not in serial or 'ok=true' not in (guest / 'tdr-dmesg.log').read_text():
        raise RuntimeError('Missing GA106 R615 TDR channel reset ok=true in serial/tdr-dmesg')
    from PIL import Image, ImageChops
    for kind in ('r615', 'nvk'):
        pa, pb = guest / f'zink-{kind}-a.png', guest / f'zink-{kind}-b.png'
        a, b = pa.read_bytes(), pb.read_bytes()
        if not a.startswith(b'\x89PNG\r\n\x1a\n') or not b.startswith(b'\x89PNG\r\n\x1a\n') or a == b:
            raise RuntimeError(f'Missing animated Zink glxgears capture for {kind}')
        with Image.open(pa) as ia, Image.open(pb) as ib:
            w, h = ia.size
            box = (100, 100, w - 100, h - 100)
            ba, bb = ia.crop(box).convert('RGB'), ib.crop(box).convert('RGB')
            for label, img in ((f'zink-{kind}-a', ba), (f'zink-{kind}-b', bb)):
                r, g, bl = img.split()
                red_px = ImageChops.subtract(r, ImageChops.lighter(g, bl)).point(lambda v: 255 if v > 80 else 0).histogram()[255]
                if red_px < 10000:
                    raise RuntimeError(f'Zink capture {label} missing rendered gear pixels (red_px={red_px})')
            diff = sum(ImageChops.difference(ba, bb).convert('L').histogram()[12:])
            if diff < 500:
                raise RuntimeError(f'Zink glxgears window body did not animate for {kind} (diff={diff})')
    glx_r615 = (guest / 'glxinfo-r615.log').read_text()
    glx_nvk = (guest / 'glxinfo-nvk.log').read_text()
    r615_ren = next((l.strip() for l in glx_r615.splitlines() if 'OpenGL renderer string:' in l), '')
    nvk_ren = next((l.strip() for l in glx_nvk.splitlines() if 'OpenGL renderer string:' in l), '')
    return {
        'nvenc_h264': True,
        'nvenc_hevc': True,
        'nvdec_h264_frames': 30,
        'nvdec_hevc_frames': 30,
        'zink_r615_renderer': r615_ren,
        'zink_nvk_renderer': nvk_ren,
        'xwayland': True,
    }


def validate(driver, serial, guest, *, cyberpunk=False, vram=False, icd=None, scanout=False, vendor=False, dlss=False, cuda=False, cuda_ai=False, mixed=False, multimon=False, ecosystem=False):
    serial = guest_markers(serial)
    if re.search(r'Kernel panic|BUG:|Oops:|A2000: FAIL|Call Trace:', serial):
        raise RuntimeError('Guest failure, see serial.log')
    if not re.search(rf'A2000: BOOT kernel=\S+ driver={driver}(?=\s|$)', serial) or 'A2000: PASS' not in serial:
        raise RuntimeError('Incomplete guest session')
    if 'Power down' not in serial:
        raise RuntimeError('Guest did not power off')
    if cuda_ai:
        return validate_cuda_ai(driver, serial, guest)
    if cuda:
        return validate_cuda(driver, serial, guest)
    if icd in ICD_TESTS:
        return validate_icd(driver, serial, guest, draw=icd == 'icd-draw')
    if vram:
        if (driver != 'nvidia' or 'A2000: VRAM VERIFIED' not in serial or
                'driver=nvidia pci=' not in serial or 'A2000: CYBERPUNK' in serial):
            raise RuntimeError('Incomplete NVIDIA memory diagnostic')
        validate_vram(guest)
        return
    if driver in ('nova', 'nova-kms'):
        connected = validate_nova(serial, guest)
        if driver == 'nova':
            validate_scanout(serial, connected)
            return
        if not connected:
            raise RuntimeError('No connected Nova display')
        pdb = re.findall(r'GA106 CE bound external PDB methods=\d+ flags=(0x[0-9a-f]+)', serial)
        cycles = pdb.count('0x9')
        if (len(pdb) < 3 or pdb[0] != '0x9'
                or (not multimon and cycles != 1)
                or (multimon and (cycles < 1 or len(pdb) % cycles != 0))
                or any(pdb[i] != ('0x9' if i % (len(pdb) // cycles) == 0 else '0x8') for i in range(len(pdb)))):
            raise RuntimeError('Expected system PDB for display CE and VRAM PDBs for GR clients')
        validate_zcull(serial, vendor=vendor or mixed or ecosystem, cycles=cycles)
    state = (guest / 'drm-state.txt').read_text()
    if 'A2000: READY' not in serial or 'active=1' not in state:
        raise RuntimeError('Missing active KMS state')
    outputs = json.loads((guest / 'outputs.json').read_text())
    # The serial port interleaves printk with guest writes, even in the
    # middle of a word. New captures record the sysfs check at the source.
    path = guest / 'connector.txt'
    if path.exists():
        card = re.search(r'A2000: DRM (card\d+) driver=', serial)
        connector = path.read_text().splitlines()
        output = next((o['name'] for o in outputs if o['active'] and card and
                       connector == [f"{card[1]}-{o['name']} connected enabled"]), None)
    else:
        output = next((o['name'] for o in outputs if o['active'] and
                       f"A2000: OUTPUT {o['name']}" in serial.splitlines()), None)
    if not output:
        raise RuntimeError('No matching physical output')
    if multimon:
        if driver != 'nova-kms':
            raise RuntimeError('Multi-monitor diagnostic requires Nova DRM')
        return validate_multimon(serial, guest)
    if ecosystem:
        if driver != 'nova-kms':
            raise RuntimeError('Ecosystem diagnostic requires Nova DRM')
        validate_nova_rm(guest)
        return validate_ecosystem(serial, guest)
    if mixed:
        if driver != 'nova-kms':
            raise RuntimeError('Mixed multi-ICD diagnostic requires Nova DRM')
        return validate_mixed(serial, guest, output)
    if cyberpunk or scanout:
        renderer = 'Found matching Vulkan physical device: NVIDIA RTX A2000'
        if vendor:
            if driver != 'nova-kms' or 'A2000: NVIDIA ICD on Nova' not in serial:
                raise RuntimeError('Missing Nova kernel and NVIDIA userspace pairing')
            validate_vendor_stack(guest)
        elif driver == 'nova-kms':
            renderer = 'Creating pixman renderer'
        elif driver != 'nvidia':
            renderer += ' (NVK GA106)'
        stage = 'SCANOUT' if scanout else 'BENCHMARK'
        if not scanout and 'A2000: CYBERPUNK game and Sway graphics environment checked' not in serial:
            raise RuntimeError('Missing graphics environment check')
        if (f'A2000: CYBERPUNK {stage} FINISHED' not in serial or
                f'driver={driver} pci=' not in serial or
                renderer not in (guest / 'sway.log').read_text()):
            raise RuntimeError('Incomplete Cyberpunk session')
        if driver == 'nova-kms':
            validate_game_scanout(serial, scanout=scanout, vendor=vendor)
        validate_cyberpunk(guest, 'nvidia' if vendor else driver, dlss=dlss)
        return
    if driver == 'nova-kms':
        validate_pixman(serial, guest, state, output)
        validate_images(guest, next(o for o in outputs if o['name'] == output))
    else:
        vk = (guest / 'vulkaninfo.log').read_text()
        if not re.search('driverName.*NVK|DRIVER_ID_MESA_NVK', vk, re.I) or '0x2531' not in vk:
            raise RuntimeError('Missing NVK on RTX A2000')
    frames = [(guest / name).read_bytes() for name in ('before.png', 'after.png')]
    if frames[0] == frames[1] or not all(f.startswith(b'\x89PNG\r\n\x1a\n') for f in frames):
        raise RuntimeError('Missing compositor frame change')


class Timeline(vfio.SerialChronology):
    MARKERS = (('linux', 'Linux version '), ('init', 'A2000: BOOT'),
               ('present', 'GA106 PRESENT display='), ('blank', 'GA106 DISABLED stamp='),
               ('render', 'A2000: RENDER'), ('kms', 'A2000: OUTPUT'),
               ('sway', 'A2000: READY'), ('probe', 'A2000: PROBE PASS'),
               ('session', 'A2000: PASS'), ('shutdown', 'Power down'))


def game_key(key):
    # QEMU's QKeyCode calls the space bar 'spc'.
    return {'keys': [{'type': 'qcode', 'data': 'spc' if key == 'space' else key}], 'hold-time': 120}


def relay_progress(line):
    # serial.log is authoritative. A closed SSH stream must not abort the
    # guest in the middle of KMS disable or GSP teardown.
    if line.startswith('A2000:') or 'GA106 PRESENT' in line or 'GA106 DISABLED' in line:
        try:
            os.write(1, (line + '\n').encode())
        except BrokenPipeError:
            pass


def boot(out, options, socket):
    record(out / 'fixture.json', preflight())
    (out / 'guest').mkdir()
    shutil.copyfile(VARS, out / 'VARS.fd')
    folder = game_share(socket.parent) if options.game in GAME_TESTS else None
    ai_dir = Path('/home/crab/Projects/a2000-linux/ai') if options.game == 'cuda-ai' else None
    if ai_dir is not None and not (ai_dir / 'SmolLM2-135M-Instruct-Q4_K_M.gguf').is_file():
        raise RuntimeError(f'Missing staged AI directory {ai_dir}')
    args = command(out, socket, options, folder, ai_dir=ai_dir)
    record(out / 'requested-command.json', args)
    timeline = Timeline(out)
    deadline = time.monotonic() + options.timeout
    with (out / 'qmp.jsonl').open('w') as log, (out / 'qemu.log').open('w') as stderr:
        control = None
        proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=stderr, stderr=stderr)
        try:
            while not socket.exists():
                if proc.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError('QMP unavailable, see qemu.log')
                time.sleep(.025)
            qmp = vfio.QMP(socket, log)
            vfio.admit_owned_qemu(proc, qmp, options.pinning or None, out)
            qmp.call('cont')
            game_input = ['right', 'left']
            if options.game == PLAY:
                import play
                control = play.Controller(out, qmp)
            pressed = None
            offset = 0
            while proc.poll() is None:
                serial = timeline.read()
                complete = serial.rfind('\n') + 1
                for line in serial[offset:complete].splitlines():
                    line = guest_markers(line)
                    relay_progress(line)
                    if options.game in (SCANOUT, PLAY):
                        match = re.fullmatch(r'A2000: CYBERPUNK WINDOW sample=(\d+)', line)
                        if match and control:
                            control.sample = int(match[1])
                        if match and pressed is None and continue_prompt(out / 'guest' / f'cyber-{int(match[1])}.png'):
                            qmp.call('send-key', game_key('space'))
                            pressed = int(match[1])
                            record(out / 'input.json', {'sample': pressed, 'key': 'space'})
                    if options.game == 'arcade' and options.driver == 'nova-kms' and line.startswith('A2000: GAME INPUT '):
                        key = line.removeprefix('A2000: GAME INPUT ')
                        if not game_input:
                            game_input = (['r', 'space', 'right', 'left']
                                          if key == 'r' and options.seconds > 5 else ['esc'])
                        if key == game_input.pop(0):
                            qmp.call('send-key', game_key(key))
                        else:
                            raise RuntimeError('Unexpected game input sequence')
                if control:
                    control.update(deadline)
                offset = complete
                if time.monotonic() >= deadline:
                    record(out / 'failure-state.json', qmp.call('query-status'))
                    raise TimeoutError('Linux guest timeout')
                time.sleep(.1)
            if proc.returncode:
                raise RuntimeError(f'QEMU exited with {proc.returncode}')
            is_vendor = options.driver == 'nova-kms' and options.game in (*VENDOR_GAMES, *DLSS_GAMES)
            is_dlss = options.game in DLSS_GAMES
            result = validate(options.driver, timeline.read(), out / 'guest',
                              cyberpunk=options.game in BENCHMARKS,
                              vram=options.game == 'vram', icd=options.game if options.game in ICD_TESTS else None,
                              scanout=options.game in (SCANOUT, PLAY), vendor=is_vendor, dlss=is_dlss,
                              cuda=options.game == 'cuda', cuda_ai=options.game == 'cuda-ai', mixed=options.game == MIXED, multimon=options.game == MULTIMON, ecosystem=options.game == ECOSYSTEM)
            # mapped-xattr evidence is private to the QEMU uid. Validate it
            # here and pass only the checked metrics back to the build user.
            if options.game in BENCHMARKS:
                import benchmark
                metrics = benchmark.validate(out / 'guest', dlss=is_dlss)
                if options.game in (BENCH_VRAM, R615_VRAM, DLSS_VRAM):
                    metrics['scanout'] = check_benchmark_pixels(timeline.read(), out / 'guest')
                record(out / 'metrics.json', metrics)
            elif options.game == PLAY:
                record(out / 'metrics.json', play.verify(timeline.read(), out, matched_captures, distinct_flip))
            elif options.game == SCANOUT:
                record(out / 'metrics.json', check_game_pixels(timeline.read(), out / 'guest', pressed))
            elif options.game in ('cuda', 'cuda-ai', MIXED, MULTIMON, ECOSYSTEM):
                record(out / 'metrics.json', result)
            elif options.game == 'vram':
                record(out / 'metrics.json', validate_vram(out / 'guest'))
        finally:
            if control:
                control.close()
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
            vfio.require_reserved(vfio.preflight())


def record(path, data):
    path.write_text(json.dumps(data, indent=2) + '\n')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--driver', choices=('nova', 'nova-kms', 'nouveau', 'nvidia'), required=True)
    parser.add_argument('--seconds', type=int, required=True)
    parser.add_argument('--timeout', type=int, required=True)
    parser.add_argument('--game', choices=('arcade', MIXED, MULTIMON, ECOSYSTEM, *GAME_TESTS, 'vram', *R615_TESTS), default='arcade')
    parser.add_argument('--pinning')
    parser.add_argument('--launch')
    options = parser.parse_args()
    if not 1 <= options.timeout <= 300 or not 1 <= options.seconds < options.timeout:
        parser.error('require 1 <= seconds < timeout <= 300')
    if options.game in (MIXED, ECOSYSTEM) and options.driver != 'nova-kms':
        parser.error('Mixed/Ecosystem diagnostic requires Nova DRM')
    if options.game in (*VENDOR_GAMES, DLSS_VRAM, SCANOUT, BENCH_VRAM, PLAY) and options.driver != 'nova-kms':
        parser.error('Cyberpunk VRAM scanout sampling requires Nova DRM')
    if options.game == DLSS and options.driver not in ('nvidia', 'nova-kms'):
        parser.error('DLSS requires the NVIDIA reference or Nova DRM')
    if options.game == 'cyberpunk' and options.driver == 'nova':
        parser.error('Cyberpunk requires a KMS driver')
    if options.driver == 'nvidia' and options.game == 'arcade':
        parser.error('NVIDIA reference requires Cyberpunk, ICD, CUDA or VRAM diagnostic')
    if options.game in R615_TESTS and options.driver not in ('nvidia', 'nova-kms'):
        parser.error('R615 diagnostic requires the NVIDIA reference or Nova DRM')
    if options.game == 'vram' and options.driver != 'nvidia':
        parser.error('VRAM diagnostic requires the NVIDIA reference')
    if options.launch:
        if not re.fullmatch(r'run-[0-9]+-[0-9]+', options.launch):
            parser.error('bad invocation')
        out = LOGS / options.launch
        with open('/run/lock/aluminos-vfio.lock', 'w') as lock, tempfile.TemporaryDirectory() as temp:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            try:
                boot(out, options, Path(temp) / 'qmp.sock')
            finally:
                # Detach the private read-only mount before TemporaryDirectory
                # attempts recursive cleanup, including failed launches.
                volume = Path(temp) / 'volume'
                if volume.is_mount():
                    subprocess.run(['umount', '--lazy', volume], check=True)
        return
    import image
    out = LOGS / f'run-{time.time_ns()}-{os.getpid()}'
    out.mkdir(parents=True)
    print(f'Invocation: {out}', flush=True)
    checks = {'nova': 'nova-scanout', 'nova-kms': 'nova-kms-nvk-wayland', 'nouveau': 'wayland-reference',
              'nvidia': 'nvidia-cyberpunk'}
    kernel_mode = os.environ.get('ALUMINOS_A2000_KERNEL', 'stock') or 'stock'
    if kernel_mode not in ('stock', 'dev'):
        parser.error('ALUMINOS_A2000_KERNEL must be stock or dev')
    dev_kernel = options.driver == 'nvidia' and kernel_mode == 'dev'
    outcome = dict(success=False, driver=options.driver, game=options.game, check=checks[options.driver],
                   kernel='dev' if options.driver in ('nova', 'nova-kms') or dev_kernel else 'stock')
    try:
        if options.driver in ('nova', 'nova-kms') or dev_kernel:
            with (out / 'kernel.log').open('w') as log:
                subprocess.run([ROOT / 'scripts/a2000-linux/kernel.sh'], stdout=log, stderr=subprocess.STDOUT, check=True)
        if dev_kernel:
            release = (image.NOVA / 'build/include/config/kernel.release').read_text().strip()
            with (out / 'nvidia-kbuild.log').open('w') as log:
                image.nvidia.prepare_dev(image.NOVA / 'linux', image.NOVA / 'build', release, log=log)
        is_vendor = options.driver == 'nova-kms' and options.game in (*VENDOR_GAMES, *DLSS_GAMES)
        is_dlss = options.game in DLSS_GAMES
        if (options.driver == 'nova-kms' and options.game not in (*R615_TESTS, *VENDOR_GAMES, *DLSS_GAMES)) or (
                options.driver == 'nouveau' and options.game == 'cyberpunk'):
            with (out / 'nvk.log').open('w') as log:
                subprocess.run([sys.executable, '-B', ROOT / 'scripts/a2000-linux/nvk.py'],
                               stdout=log, stderr=subprocess.STDOUT, check=True)
            outcome['nvk_icd_sha256'] = digest(image.nvk_icd(options.driver))
        if options.game in ('cuda', 'cuda-ai'):
            outcome['check'] = f'{options.driver}-{options.game}'
            image.build(out, options.driver, cuda=True, dev_kernel=dev_kernel)
        elif options.game == MIXED:
            outcome['check'] = f'{options.driver}-mixed'
            image.build(out, options.driver, mixed=True, dev_kernel=dev_kernel)
        elif options.game == MULTIMON:
            outcome['check'] = f'{options.driver}-multimon'
            image.build(out, options.driver, dev_kernel=dev_kernel)
        elif options.game == ECOSYSTEM:
            outcome['check'] = f'{options.driver}-ecosystem'
            image.build(out, options.driver, ecosystem=True, dev_kernel=dev_kernel)
        elif options.game in ICD_TESTS:
            outcome['check'] = f'{options.driver}-nvidia-{options.game}'
            image.build(out, options.driver, icd=True, dev_kernel=dev_kernel)
        elif options.game == 'vram':
            outcome['check'] = 'nvidia-vram'
            image.build(out, options.driver, vram=True, dev_kernel=dev_kernel)
        else:
            if options.game in (*VENDOR_GAMES, *DLSS_GAMES, SCANOUT, BENCH_VRAM, PLAY):
                outcome['check'] = f'{options.driver}-{options.game}'
            image.build(out, options.driver, cyberpunk=options.game in GAME_TESTS,
                        vendor_game=is_vendor, dlss=is_dlss, dev_kernel=dev_kernel)
        if options.game in ('cuda', 'cuda-ai'):
            outcome['libcuda_sha256'] = digest(image.nvidia.PAYLOAD / 'usr/lib/libcuda.so.1')
        elif options.game in (MIXED, ECOSYSTEM):
            outcome['nvidia_icd_sha256'] = digest(image.nvidia_icd())
            outcome['libcuda_sha256'] = digest(image.nvidia.PAYLOAD / 'usr/lib/libcuda.so.1')
        elif options.driver == 'nvidia' or options.game in (*ICD_TESTS, *VENDOR_GAMES, *DLSS_GAMES):
            outcome['nvidia_icd_sha256'] = digest(image.nvidia_icd())
        outcome['image_identity'] = {name: digest(out / name) for name in ('vmlinuz', 'initramfs.zst')}
        subprocess.run(['sudo', '-n', sys.executable, '-B', *sys.argv, '--launch', out.name], check=True)
        if options.game in (*GAME_TESTS, 'vram', 'cuda', 'cuda-ai', MIXED, MULTIMON, ECOSYSTEM):
            key = {'cyberpunk': 'benchmark', R615: 'benchmark', R615_VRAM: 'instrumented_benchmark',
                   DLSS: 'benchmark', DLSS_VRAM: 'instrumented_benchmark',
                   SCANOUT: 'scanout', BENCH_VRAM: 'instrumented_benchmark', PLAY: 'play',
                   'vram': 'vram', 'cuda': 'cuda', 'cuda-ai': 'cuda_ai', MIXED: 'mixed',
                   MULTIMON: 'multimon', ECOSYSTEM: 'ecosystem'}[options.game]
            outcome[key] = json.loads((out / 'metrics.json').read_text())
        outcome['success'] = True
    finally:
        record(out / 'outcome.json', outcome)


if __name__ == '__main__':
    main()
