#!/usr/bin/env python3
"""Spark-only physical-input/scanout reproductions; no local VM or golden from a bad run.

Run with a retained Browser case directory and a new ignored/external output.
The extra H is real HTML text, rendered by the same browser/font stack as the
document. Its solid vertical stems provide an independent corruption oracle.
Each report is kept even if another check fails. A passing QMP ACK alone is
never treated as evidence of input, focus, paint or latency.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import socket
import struct
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]


def fixture(directory):
    spec = importlib.util.spec_from_file_location('https_fixture', ROOT / 'xtask/https_fixture.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    original = module.browser_page
    def page(nonce):
        return original(nonce).replace(b'</html>', b'''<div id="font-probe" style="position:fixed;
left:32px;top:480px;width:128px;height:80px;background:white;color:black;
font:48px/64px 'Liberation Sans';">H</div><div style="position:fixed;
left:192px;top:480px;width:64px;height:32px;background:white;color:black;
font:20px/24px 'Liberation Sans';">o</div>
<div id="usability-ready" style="position:fixed;left:800px;top:620px;width:8px;height:8px"></div>
<script>window.addEventListener('load', async () => {
  await document.fonts.ready;
  requestAnimationFrame(() => requestAnimationFrame(() => {
    document.getElementById('usability-ready').style.backgroundColor='rgb(9,173,73)';
  }));
});</script></html>''')
    module.browser_page = page
    module.serve(Path(directory), handshake_timeout=30)


class Qmp:
    def __init__(self, path):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.settimeout(10)
        self.socket.connect(str(path))
        self.stream = self.socket.makefile('rwb')
        json.loads(self.stream.readline())
        self.call('qmp_capabilities')

    def call(self, name, arguments=None):
        command = {'execute': name}
        if arguments is not None:
            command['arguments'] = arguments
        self.stream.write(json.dumps(command).encode() + b'\n')
        self.stream.flush()
        while True:
            result = json.loads(self.stream.readline())
            if 'error' in result:
                raise RuntimeError(result)
            if 'return' in result:
                return result['return']

    def input(self, events):
        self.call('input-send-event', {'events': events})

    def move(self, x, y):
        self.input([{'type': 'abs', 'data': {'axis': axis, 'value': round(value * 32767 / maximum)}}
                    for axis, value, maximum in [('x', x, 1023), ('y', y, 767)]])

    def key(self, key, down):
        self.input([{'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': key}}}])

    def chord(self, key):
        self.key('ctrl', True)
        self.key(key, True)
        self.key(key, False)
        self.key('ctrl', False)


def run(case, out, fat=None):
    # This restriction is intentional: the user prohibited reruns on their PC.
    if socket.gethostname().split('.')[0] not in ('spark-a862', 'spark-acb5'):
        raise RuntimeError('Reproductions may execute only on the Spark runners')
    out.mkdir(parents=True, exist_ok=False)
    fat = fat or next(case.parent.glob('build/*/browser*/fat'))
    shutil.copytree(fat, out / 'fat')
    shutil.copy(case / 'CODE.fd', out / 'CODE.fd')
    shutil.copy(ROOT / 'toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd'
                if 'aarch64-' in case.name else '/usr/share/OVMF/OVMF_VARS_4M.fd', out / 'VARS.fd')
    (out / 'VARS.fd').chmod(0o600)
    subprocess.run([sys.executable, str(ROOT / 'xtask/https_fixture.py'), 'prepare', str(out / 'https')], check=True)
    for name in ['boot-time', 'https-root.der', 'https-nonce']:
        dest = out / 'fat' / name
        dest.chmod(0o600)
        dest.write_bytes(struct.pack('<Q', int(time.time())) if name == 'boot-time' else (out / 'https' / name).read_bytes())
    args = shlex.split((case / 'command.txt').read_text())
    if '&&' in args:
        args = args[args.index('&&') + 1:]
    # A retained launch bundle may be copied to another Spark. Relocate only
    # files rooted beside its explicitly bundled QEMU; keep the original
    # command and its digest, and record every effective argument separately.
    if (case / Path(args[0]).name).is_file():
        original_root = str(Path(args[0]).parent) + '/'
        args = [arg.replace(original_root, str(case) + '/') for arg in args]
    control = Path(f'/tmp/aluminos-ux-{os.getpid()}.sock')
    for i, arg in enumerate(args):
        if arg == '-qmp': args[i + 1] = f'unix:{control},server=on,wait=off'
        if arg == '-chardev': args[i + 1] = f'file,id=uart,path={out}/serial.log'
        if arg == '-serial' and args[i + 1] == 'stdio': args[i + 1] = f'file:{out}/serial.log'
        if arg == '-drive':
            if 'file=fat:ro:' in args[i + 1]:
                args[i + 1] = args[i + 1].split('file=fat:ro:')[0] + f'file=fat:ro:{out}/fat'
            elif 'if=pflash,format=raw,file=' in args[i + 1]:
                args[i + 1] = f'if=pflash,format=raw,file={out}/VARS.fd'
    (out / 'argv.json').write_text(json.dumps(args, indent=2))
    def digest(path): return hashlib.sha256(Path(path).read_bytes()).hexdigest()
    provenance = dict(host=socket.gethostname(), retained_launch_case=str(case),
        fat_source=str(fat), kernel_sha256=digest(fat / 'kernel'),
        resources_sha256=digest(fat / 'browser-resources.tar'),
        reproduction_sha256=digest(__file__), qemu_sha256=digest(args[0]),
        launch_command_sha256=digest(case / 'command.txt'),
        scope='unperturbed usability regression')
    if 'qemu-system-x86_64' in args[0]:
        pins = dict(line.split('=',1) for line in (ROOT/'xtask/dependencies.txt').read_text().splitlines()
                    if '=' in line and not line.startswith('#'))
        if provenance['qemu_sha256'] != pins['qemu_smp_binary']:
            raise RuntimeError('x86 reproduction requires the pinned SMP QEMU')
        if digest(out/'VARS.fd') != pins['OVMF_VARS_4M.fd']:
            raise RuntimeError('fresh VARS pin mismatch')
        if digest(case/'CODE.fd') != pins['OVMF_CODE_4M.no-net.fd']:
            raise RuntimeError('network CODE firmware pin mismatch')
        if args[args.index('-smp')+1]!='4' or args[args.index('-accel')+1]!='tcg,thread=single':
            raise RuntimeError('x86 reproduction requires exactly four CPUs and single-thread TCG')
    manifest = fat.parents[3] / 'source-manifest.json'
    if manifest.is_file():
        shutil.copyfile(manifest, out / 'source-manifest.json')
        provenance['source_manifest_sha256'] = digest(manifest)
    (out / 'provenance.json').write_text(json.dumps(provenance, indent=2) + '\n')
    reports = {}
    server = subprocess.Popen([sys.executable, __file__, '--fixture', str(out / 'https')],
                              stdout=open(out / 'https.log', 'wb'), stderr=subprocess.STDOUT)
    child = None
    try:
        for _ in range(100):
            if (out / 'https/ready').exists(): break
            if server.poll() is not None: raise RuntimeError('HTTPS fixture startup failed')
            time.sleep(.05)
        child = subprocess.Popen(args, cwd=case, stdout=open(out / 'qemu.log', 'wb'), stderr=subprocess.STDOUT)
        for _ in range(100):
            if control.exists(): break
            if child.poll() is not None: raise RuntimeError('QEMU startup failed')
            time.sleep(.05)
        qmp = Qmp(control)
        qmp.call('cont')
        boot = time.monotonic()
        entering = None
        capture_id = 0
        def capture():
            nonlocal capture_id
            capture_id += 1
            path = out / f'scanout-{capture_id:04}.ppm'
            qmp.call('screendump', {'filename': str(path)})
            data = path.read_bytes()
            match = re.match(rb'P6\s+(\d+)\s+(\d+)\s+255\s', data)
            if not match or (int(match[1]), int(match[2])) != (1024, 768):
                raise RuntimeError('unexpected scanout format')
            return data[match.end():]
        def pixel(image, x, y): return image[(y * 1024 + x) * 3:(y * 1024 + x + 1) * 3]
        def crop(image, x, y, w, h):
            return b''.join(image[((y + row) * 1024 + x) * 3:((y + row) * 1024 + x + w) * 3] for row in range(h))
        while time.monotonic() - boot < 240:
            serial = (out / 'serial.log').read_text(errors='replace') if (out / 'serial.log').exists() else ''
            if entering is None and 'browser-startup stage=entry ' in serial: entering = time.monotonic()
            if 'BROWSER fatal' in serial or child.poll() is not None: raise RuntimeError('guest failed during startup')
            if 'browser-response id=1 finish=0' in serial:
                baseline = capture()
                if (pixel(baseline, 80, 160) == bytes((220, 238, 255))
                    and pixel(baseline, 70, 600) == b'\xff\xff\xff'
                    and pixel(baseline, 834, 690) == bytes((9,173,73))):
                    break
            time.sleep(.1)
        else: raise RuntimeError('document never reached scanout')
        elapsed = time.monotonic() - (entering if entering is not None else boot)
        reports['browser_load'] = {'pass': elapsed <= 10, 'seconds': elapsed, 'limit_seconds': 10}
        reports['baseline'] = {'pass': True, 'capture': capture_id}
        # A capital H has two continuous solid vertical stems, unlike the prior
        # whole-page oracle which only counted some dark pixels somewhere.
        region = crop(baseline, 64, 548, 70, 70)
        columns = []
        for x in range(70):
            best = current = 0
            for y in range(70):
                black = max(region[(y * 70 + x) * 3:(y * 70 + x + 1) * 3]) < 32
                current = current + 1 if black else 0
                best = max(best, current)
            columns.append(best)
        reports['font_stems'] = {'pass': sum(v >= 30 for v in columns) >= 4, 'continuous_stems': columns}
        # Curves are essential: the damaged font still renders a straight H
        # correctly. Reference the shipped font through Linux FreeType, then
        # check high-coverage interior pixels, allowing integer placement shifts
        # and differences in edge antialiasing/hinting between FreeType builds.
        import io
        import tarfile
        from PIL import ImageFont
        with tarfile.open(out / 'fat/browser-resources.tar') as resources:
            font_bytes = resources.extractfile('res/fonts/LiberationSans-Regular.ttf').read()
        font = ImageFont.truetype(io.BytesIO(font_bytes), 20, layout_engine=ImageFont.Layout.BASIC)
        mask, _ = font.getmask2('o', mode='L')
        best = None
        for x0 in range(222, 229):
            for y0 in range(548, 565):
                error = holes = 0
                for y in range(mask.size[1]):
                    for x in range(mask.size[0]):
                        expected = mask.getpixel((x,y))
                        observed = 255-pixel(baseline,x0+x,y0+y)[0]
                        error += (expected-observed)**2
                        holes += expected>=224 and observed<128
                candidate=(error,holes,x0,y0)
                if best is None or candidate[0]<best[0]:best=candidate
        reports['font_curves']={'pass':best[1]<=1,'missing_interior_pixels':best[1],
            'squared_error':best[0],'position':list(best[2:]),'reference_freetype':ImageFont.core.freetype2_version}
        samples = []
        pointer = baseline
        for x, y in [(300, 600), (340, 600), (380, 600), (420, 600), (460, 600)]:
            before = crop(pointer, x, y, 24, 28)
            began = time.monotonic()
            qmp.move(x, y)
            while time.monotonic() - began < 5:
                pointer = capture()
                if crop(pointer, x, y, 24, 28) != before: break
                time.sleep(.01)
            samples.append(time.monotonic() - began)
        reports['cursor_latency'] = {'pass': max(samples) <= .1, 'seconds': samples, 'limit_seconds': .1}
        pointer = crop(pointer, 460, 600, 24, 28)
        colors = [pointer[i:i + 3] for i in range(0, len(pointer), 3)]
        reports['cursor_shape'] = {'pass': colors.count(b'\x00\x00\x00') >= 12 and colors.count(b'\xff\xff\xff') >= 12}
        qmp.move(10, 10)
        time.sleep(2)
        outside = capture()
        reports['cursor_artifacts'] = {'pass': crop(outside, 280, 580, 220, 60) == crop(baseline, 280, 580, 220, 60)}
        # Reproduce the reported horizontal trails above the address field.
        # This is outside the browser body and was missed by the old body-only
        # comparison. Leave each position only after its cursor is visible.
        def sweep_top_strip(reference):
            arrivals = []
            for x, y in [(120, 8), (180, 15), (240, 22), (300, 28), (360, 12), (420, 24)]:
                qmp.move(x, y)
                began = time.monotonic()
                while time.monotonic() - began < 5:
                    image = capture()
                    if pixel(image,x,y) in (b'\x00\x00\x00', b'\xff\xff\xff'): break
                    time.sleep(.02)
                else: raise RuntimeError('top-strip pointer did not arrive')
                arrivals.append(capture_id)
            qmp.move(10, 100)
            began = time.monotonic()
            while time.monotonic() - began < 5:
                image = capture()
                if pixel(image,10,100) in (b'\x00\x00\x00', b'\xff\xff\xff'): break
                time.sleep(.02)
            else: raise RuntimeError('pointer did not leave top strip')
            expected = crop(reference, 60, 0, 800, 32)
            actual = crop(image, 60, 0, 800, 32)
            changed = sum(actual[i:i+3] != expected[i:i+3] for i in range(0, len(actual), 3))
            return dict(pass_=changed == 0, changed_pixels=changed,
                        capture=capture_id, arrival_captures=arrivals)
        top = sweep_top_strip(baseline)
        top['pass'] = top.pop('pass_')
        reports['cursor_top_strip_artifacts'] = top
        qmp.move(180, 50)
        qmp.input([{'type': 'btn', 'data': {'button': 'left', 'down': True}}])
        qmp.input([{'type': 'btn', 'data': {'button': 'left', 'down': False}}])
        # Cross-device queues do not carry a common timestamp. Confirm the
        # actual pointer-driven focus before sending keyboard input, just as
        # the established physical-input gates wait for each interaction.
        began = time.monotonic()
        focused = False
        while time.monotonic() - began < 5:
            selected = capture()
            colors = crop(selected, 130, 38, 180, 20)
            if sum(colors[i:i+3] == bytes((164,193,235)) for i in range(0,len(colors),3)) >= 100:
                focused = True; break
            time.sleep(.02)
        reports['urlbar_click_focus'] = {'pass':focused, 'seconds':time.monotonic()-began}
        qmp.key('x', True); qmp.key('x', False)
        qmp.move(10, 100)
        began = time.monotonic()
        while True:
            edited = capture()
            field = crop(edited, 130, 38, 250, 24)
            first = crop(edited, 80, 38, 30, 24)
            ink = sum(max(first[i:i+3]) < 100 for i in range(0,len(first),3))
            typed = field == b'\xff' * len(field) and ink >= 4
            if typed or time.monotonic()-began >= 5: break
            time.sleep(.02)
        reports['urlbar_click_type'] = {'pass': typed,
                                       'reason': 'click then x must replace the selected URL, leaving the rest of the field empty'}
        top = sweep_top_strip(edited)
        top['pass'] = top.pop('pass_')
        reports['cursor_top_strip_after_click'] = top
        (out / 'results.json').write_text(json.dumps(reports, indent=2) + '\n')
        print(json.dumps(reports, indent=2), flush=True)
        return 0 if all(record['pass'] for record in reports.values()) else 1
    except Exception as error:
        reports['execution']={'pass':False,'reason':repr(error)}
        (out/'results.json').write_text(json.dumps(reports,indent=2)+'\n')
        raise
    finally:
        if child is not None:
            if child.poll() is None: child.terminate()
            try: child.wait(timeout=5)
            except subprocess.TimeoutExpired: child.kill(); child.wait()
        server.terminate()
        try: server.wait(timeout=5)
        except subprocess.TimeoutExpired: server.kill(); server.wait()
        control.unlink(missing_ok=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--case-dir', type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--fat-dir', type=Path,
                        help='explicit new build; retains the original pinned launch contract')
    parser.add_argument('--fixture')
    args = parser.parse_args()
    if socket.gethostname().split('.')[0] not in ('spark-a862', 'spark-acb5'):
        parser.error('Spark execution only; local reruns are prohibited')
    if args.fixture:
        fixture(args.fixture)
    else:
        if not args.case_dir or not args.output: parser.error('--case-dir and --output are required')
        sys.exit(run(args.case_dir.resolve(), args.output.resolve(),
                     args.fat_dir.resolve() if args.fat_dir else None))
