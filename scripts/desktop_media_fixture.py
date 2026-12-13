"""Invocation-owned Derp media server for the native desktop acceptance workflow."""
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import subprocess
import time


def server_build(root):
    lock = root/'toolchains/cxx/current/desktop-sources.lock'
    entries = {name: (revision, url) for revision, name, url in
               (line.split() for line in lock.read_text().splitlines() if line.strip())}
    revision, url = entries['DerpEcosystem/vendor/derp-media-server']
    ui_revision, ui_url = entries['DerpUI']
    cache = root/'target/desktop-media-server'/f'{revision}-{ui_revision[:12]}'
    cache.mkdir(parents=True, exist_ok=True)
    source = cache/'source'
    derp_ui = cache/'derp-ui'
    with (cache/'build.lock').open('a') as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        if not (cache/'ready').exists():
            for dest, rev, name, remote_url in (
                (source, revision, 'DerpEcosystem/vendor/derp-media-server', url),
                (derp_ui, ui_revision, 'DerpUI', ui_url),
            ):
                subprocess.run(['git', 'init', '-q', dest], check=True)
                local = root.parent/name
                git = ['git', '-C', dest]
                pinned = root/'target/desktop-sources'/f'{rev}.git'
                remote = pinned if pinned.is_dir() else local if (local/'.git').exists() else remote_url
                subprocess.run([*git, 'fetch', '--update-shallow', '--depth=1', remote, rev], check=True)
                subprocess.run([*git, 'checkout', '--detach', rev], check=True)
            for args in (['bun','install','--frozen-lockfile','--ignore-scripts'],
                         ['bun','--bun','run','build:client'], ['cargo','build','--release','--locked','--target-dir',cache/'cargo']):
                subprocess.run(args, cwd=source, check=True)
            if not (source/'dist/client/index.html').is_file():
                raise ValueError('media web client build did not produce index.html')
            (cache/'ready').touch()
    return cache/'cargo/release/derp-media-server', source/'dist/client'


@contextmanager
def serve(root, directory):
    executable, web = server_build(root)
    work = directory/'media-fixture'
    work.mkdir()
    library = work/'library'
    library.mkdir()
    (library/'AluminOS acceptance.txt').write_text('Copper meadow document\n')
    config = work/'config.json'
    config.write_text(json.dumps(dict(mediaDir=str(library), dataPath=str(work/'data'),
                                      port=0, fileSearch=dict(enabled=True))))
    home = work/'home'
    home.mkdir()
    env = dict(PATH=os.environ['PATH'], HOME=str(home), CONFIG_PATH=str(config),
               BIND_HOST='127.0.0.1', DERP_MEDIA_WEB_ROOT=str(web))
    log = work/'server.log'
    with log.open('wb') as output:
        server = subprocess.Popen([executable,'--production'], cwd=work, env=env,
                                  stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                if server.poll() is not None:
                    raise RuntimeError(f'media fixture exited {server.returncode}: {log}')
                for line in log.read_bytes().split(b'\n')[:-1]:
                    if not line.startswith(b'DERP_SERVER_READY='):
                        continue
                    ready = json.loads(line.partition(b'=')[2])
                    if ready['pid'] != server.pid or not 1 <= ready['port'] <= 65535:
                        raise ValueError('media fixture readiness identity mismatch')
                    yield f"http://127.0.0.1:{ready['port']}"
                    if server.poll() is not None:
                        raise RuntimeError('media fixture stopped during desktop run')
                    return
                time.sleep(.05)
            raise TimeoutError(f'media fixture did not become ready: {log}')
        finally:
            if server.poll() is None:
                server.terminate()
                try:
                    server.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()


def configure_desktop_fixture(image, directory, origin):
    from browser_volume import debug
    path = '/etc/aluminos/desktop.json'
    previous = debug(image, 'cat '+path) if b'Inode:' in debug(image, 'stat '+path) else None
    workspaces = {f'1-workspace-{index}': {'opening': mode} for index, mode in
                  enumerate(('floating', 'floating', 'full', 'thirds'))}
    workspaces['1-workspace-3']['wallpaper'] = 'folds.webp'
    config = {'version': 1, 'mediaServer': origin, 'active': {'1': '1-workspace-0'},
              'outputs': {'1': {'workspaces': workspaces}}}
    replace_desktop_config(image, directory, json.dumps(config).encode())
    return previous


def replace_desktop_config(image, directory, content):
    from browser_volume import debug, run
    path = '/etc/aluminos/desktop.json'
    exists = b'Inode:' in debug(image, 'stat '+path)
    if content is None:
        if exists:
            run(['debugfs','-w','-R','rm '+path,str(image)])
        if b'Inode:' in debug(image, 'stat '+path):
            raise ValueError('desktop fixture preferences survived retirement')
        return
    file = directory/'desktop-fixture-config.json'
    commands = ('rm '+path+'\n' if exists else '') + f'write "{file}" {path}\n'
    for field in ('uid', 'gid'):
        commands += f'set_inode_field {path} {field} 1000\n'
    try:
        with open(file, 'xb', opener=lambda name, flags: os.open(name, flags, 0o600)) as staged:
            staged.write(content)
        run(['debugfs','-w',str(image)], input=commands.encode())
    finally:
        file.unlink(missing_ok=True)
    if debug(image,'cat '+path) != content:
        raise ValueError('desktop media fixture configuration did not reach transaction root')


def verify_bottom_panel(serial, capture, directory, deadline):
    import re
    from PIL import Image
    regions = re.findall(r'shell-region x=(\d+) y=(\d+) width=(\d+) height=(\d+) target=0\b', serial)
    while time.monotonic() < deadline:
        width, height, pixels = capture()
        for region in reversed(regions):
            x, y, w, h = map(int, region)
            if x != 0 or w != width or not 0 < h <= 40 or y+h != height:
                continue
            panel = Image.frombytes('RGB', (width, height), pixels).crop((0, y, w, height)).convert('L')
            # Both ends contain painted controls. QEMU can briefly return its
            # inactive display frame after the guest has reported panel geometry.
            if all(panel.crop(box).getextrema()[1] - panel.crop(box).getextrema()[0] > 45
                   for box in ((0, 0, w//4, h), (3*w//4, 0, w, h))):
                (directory/'shell-startup.ppm').write_bytes(f'P6\n{width} {height}\n255\n'.encode() + pixels)
                return dict(x=x, y=y, width=w, height=h)
            break
        time.sleep(.1)
    raise TimeoutError('bottom panel controls did not reach scanout')


def exercise_launcher(qmp, capture, directory, deadline, progress):
    """Drive the normal shell keyboard path and read the actual guest scanout."""
    import re
    import shutil
    if not shutil.which('tesseract'):
        raise RuntimeError('desktop media scanout validation requires tesseract on the runner')

    def key(name, down):
        qmp.call('input-send-event', {'events':[{'type':'key','data':{
            'down':down, 'key':{'type':'qcode','data':name}}}]})

    def shortcut(*keys):
        for name in keys:
            key(name, True)
        for name in reversed(keys):
            key(name, False)

    def wait_text(stage, phrase, *, visible=True, popup=False):
        from PIL import Image, ImageOps
        screenshot = directory/f'launcher-{stage}.ppm'
        last_pixels = None
        while time.monotonic() < deadline:
            serial = progress()
            panic = re.search(r"thread '[^'\n]*'.*?panicked at [^\r\n]+[\r\n]+([^\r\n]+)", serial)
            if panic:
                raise RuntimeError(f'launcher {stage}: {panic.group(0).strip()}')

            if popup:
                bounds = re.findall(r'shell-popup frame=\d+ view=\d+ x=(\d+) y=(\d+) width=(\d+) height=(\d+)', serial)
                if not bounds:
                    time.sleep(.05)
                    continue
            width, height, pixels = capture()
            if pixels != last_pixels:
                screenshot.write_bytes(f'P6\n{width} {height}\n255\n'.encode() + pixels)
                ocr_input = screenshot
                if popup:
                    left, top, pw, ph = map(int, bounds[-1])
                    region = Image.frombytes('RGB', (width, height), pixels).crop((left, top, left+pw, top+ph))
                    ocr_input = directory/f'launcher-{stage}-popup.png'
                    ImageOps.invert(region.convert('L')).resize((pw*2, ph*2)).save(ocr_input)
                text = subprocess.check_output(['tesseract', ocr_input, 'stdout', '--psm', '11'],
                                               text=True, stderr=subprocess.DEVNULL,
                                               timeout=max(1, deadline-time.monotonic()))
                (directory/f'launcher-{stage}.txt').write_text(text)
                words = re.sub(r'[^a-z0-9]+', ' ', text.lower()).strip()
                if words and (phrase in words) == visible:
                    return
                last_pixels = pixels
            time.sleep(.15)
        raise TimeoutError(f'launcher {stage}: expected {phrase!r} visible={visible}')

    shortcut('meta_l', '1')
    shortcut('meta_l', 'k')
    wait_text('open', 'apps files or actions', popup=True)
    for letter in 'acceptance':
        key(letter, True)
        key(letter, False)
    wait_text('results', 'aluminos acceptance txt', popup=True)
    key('ret', True)
    key('ret', False)
    wait_text('document', 'copper meadow document')
    shortcut('meta_l', '2')
    wait_text('workspace-2', 'copper meadow document', visible=False)
    shortcut('meta_l', '1')
    wait_text('workspace-1-restored', 'copper meadow document')
    shortcut('meta_l', 'shift', '2')
    shortcut('meta_l', '1')
    wait_text('moved-off-workspace-1', 'copper meadow document', visible=False)
    shortcut('meta_l', '2')
    wait_text('moved-to-workspace-2', 'copper meadow document')
    shortcut('meta_l', 'shift', '1')
    shortcut('meta_l', '2')
    wait_text('moved-off-workspace-2', 'copper meadow document', visible=False)
    shortcut('meta_l', '1')
    wait_text('moved-back-to-workspace-1', 'copper meadow document')
    return {'workspace_round_trip':[1, 2, 1], 'group_move_round_trip':[1, 2, 1], 'shortcut':'Super+K', 'query':'acceptance', 'document':'AluminOS acceptance.txt',
            'rendered_text':'Copper meadow document'}


def check_group_corners(painted, backdrop, bounds):
    """Compare every clipped corner pixel with the wallpaper and native shadow."""
    x, y, width, height = bounds
    radius = 11
    def inside(px, py, w, h, r):
        if not (0 <= px < w and 0 <= py < h):
            return False
        dx = max(0, 2*r - 2*min(px, w-1-px)-1)
        dy = max(0, 2*r - 2*min(py, h-1-py)-1)
        return dx*dx + dy*dy <= 4*r*r
    checked = 0
    for px in (*range(radius), *range(width-radius, width)):
        for py in (*range(radius), *range(height-radius, height)):
            if inside(px, py, width, height, radius):
                continue
            at = x+px, y+py
            expected = backdrop.getpixel(at)
            for spread, alpha in ((4,6), (3,10), (2,16), (1,24)):
                if inside(px+spread, py+spread-2, width+2*spread, height+2*spread, radius+spread):
                    expected = tuple((channel*(255-alpha)+127)//255 for channel in expected)
            actual = painted.getpixel(at)
            if any(abs(a-b) > 2 for a,b in zip(actual, expected)):
                raise ValueError(f'corner pixel {at}: expected {expected}, displayed {actual}')
            checked += 1
    return checked


def check_tab_scanout(first, second, current, bounds):
    """Classify the strip and the body independently from their distinguishing pixels."""
    from PIL import ImageChops, ImageStat

    x, y, w, h = bounds
    states = []
    # The top band carries the active tab background. Captions arrive separately
    # from browser metadata and can legitimately change within one generation.
    for top, bottom, contrast in ((3, 8, 4), (36, h - 10, 12)):
        box = (x+12, y+top, x+w-12, y+bottom)
        a, b, sample = (image.crop(box) for image in (first, second, current))
        differences = ImageChops.difference(a, b).convert('L')
        mask = differences.point(lambda value: 255 if value >= contrast else 0)
        if not mask.getbbox() or mask.histogram()[255] < 32:
            return None
        distances = [sum(ImageStat.Stat(ImageChops.difference(ref, sample), mask).mean)
                     for ref in (a, b)]
        states.append(0 if distances[0] < distances[1] else 1)
    if states[0] != states[1]:
        raise ValueError(f'mixed tab generations in presented group at {bounds}')
    return states[0]


def exercise_drag_cancel(qmp, capture, directory, deadline, progress):
    """Use the focused group's presented geometry and retain both guest scanouts."""
    import re
    import usb_input
    layout = re.compile(r'shell-presented frame=(\d+) view=(\d+) x=(\d+) y=(\d+) width=(\d+) height=(\d+)')

    def observe(stage, accepts):
        while time.monotonic() < deadline:
            records = layout.findall(progress())
            if records:
                record = tuple(map(int, records[-1]))
                if accepts(record):
                    width, height, pixels = capture()
                    (directory / f'drag-{stage}.ppm').write_bytes(
                        f'P6\n{width} {height}\n255\n'.encode() + pixels)
                    return record, width, height
            time.sleep(.05)
        raise TimeoutError(f'no matching presented geometry for {stage}')

    initial, width, height = observe('before', lambda record: True)
    frame, view, x, y, w, h = initial
    dx = 24 if x + w + 24 <= width else -min(x, 24)
    dy = 20 if y + h + 20 <= height else -min(y, 20)
    if not (dx or dy):
        raise ValueError('drag requires a floating window with room to move')

    def move(px, py):
        if usb_input.enabled():
            usb_input.move(qmp, px, py, width, height)
        else:
            qmp.call('input-send-event', {'events': [
                {'type':'abs','data':{'axis':axis,'value':round(coord*32767/(extent-1))}}
                for axis, coord, extent in [('x',px,width), ('y',py,height)]]})

    def button(down):
        if usb_input.enabled():
            usb_input.pointer_button(qmp, 'left', down, deadline, progress)
        else:
            qmp.call('input-send-event', {'events':[{'type':'btn','data':{'down':down,'button':'left'}}]})

    move(x+16, y+18)
    button(True)
    try:
        move(x+16+dx, y+18+dy)
        moved, _, _ = observe('moving', lambda r: r[0] > frame and r[1:] == (view,x+dx,y+dy,w,h))
        qmp.call('send-key', {'keys':[{'type':'qcode','data':'esc'}]})
        restored, _, _ = observe('cancelled', lambda r: r[0] > moved[0] and r[1:] == initial[1:])
    finally:
        button(False)
    move(x+16, y+18)
    button(True)
    try:
        move(width-1, height//2)
    finally:
        button(False)
    gap, panel = 8, 32
    right_start = (width-gap)//2 + gap
    expected = (view, right_start, gap, width-gap-right_start, height-panel-2*gap)
    snapped, _, _ = observe('snapped-right', lambda r: r[0] > restored[0] and r[1:] == expected)
    visible = re.compile(layout.pattern.replace('shell-presented', 'shell-visible'))
    tabs = re.compile(layout.pattern.replace('shell-presented', 'shell-tab').replace('view=', 'action='))

    def entries(pattern, frame_number):
        return [tuple(map(int, values[1:])) for values in pattern.findall(progress())
                if int(values[0]) == frame_number]

    candidates = [entry for entry in entries(visible, snapped[0]) if entry[0] != view]
    if not candidates:
        raise ValueError('expected a second visible window to receive the document')
    target_view, tx, ty, tw, th = candidates[-1]

    def drag(start, end):
        move(*start)
        button(True)
        try:
            move(*end)
        finally:
            button(False)

    drag((right_start + 16, gap + 18), (tx + tw//2, ty + 18))
    grouped, _, _ = observe('grouped', lambda r: r[0] > snapped[0] and r[1:] == (view,tx,ty,tw,th)
                            and len(entries(tabs, r[0])) == 2
                            and all(entry[0] != target_view for entry in entries(visible, r[0])))
    from PIL import Image

    def chord(*names):
        for down, sequence in ((True, names), (False, reversed(names))):
            for name in sequence:
                qmp.call('input-send-event', {'events':[{'type':'key','data':{
                    'down':down, 'key':{'type':'qcode','data':name}}}]})

    chord('meta_l', 'alt', 'tab')
    receiving, _, _ = observe('receiving-tab', lambda r: r[0] > grouped[0] and r[1:] == (target_view,tx,ty,tw,th))
    with Image.open(directory/'drag-grouped.ppm') as document:
        # Focus can change while the compositor retains the whole previous group.
        # Wait for the new strip and client to reach scanout before using them as a reference.
        while time.monotonic() < deadline:
            sw, sh, pixels = capture()
            browser = Image.frombytes('RGB', (sw, sh), pixels)
            if check_tab_scanout(document, browser, browser, (tx, ty, tw, th)) == 1:
                browser.save(directory/'receiving-tab.png')
                break
            time.sleep(.02)
        else:
            raise TimeoutError('receiving tab did not publish its new strip and body')
        chord('meta_l', 'alt', 'tab')
        samples = 0
        while time.monotonic() < deadline:
            sw, sh, pixels = capture()
            sample = Image.frombytes('RGB', (sw, sh), pixels)
            try:
                displayed = check_tab_scanout(document, browser, sample, (tx, ty, tw, th))
            except ValueError:
                sample.save(directory/'mixed-tab.png')
                raise
            samples += 1
            if displayed == 0:
                break
        else:
            raise TimeoutError('document tab did not return after Super+Alt+Tab')
    grouped, _, _ = observe('document-tab', lambda r: r[0] > receiving[0] and r[1:] == (view,tx,ty,tw,th)
                            and len(entries(tabs, r[0])) == 2)
    # Merge appends the document after the receiving group's existing tab.
    _, tab_x, tab_y, tab_w, tab_h = max(entries(tabs, grouped[0]))
    start = (tab_x + tab_w//2, tab_y + tab_h//2)
    end = (max(20, min(width-20, start[0]+48)), min(height-panel-20, start[1]+96))
    drag(start, end)
    close_controls = re.compile(layout.pattern.replace('shell-presented', 'shell-close-control'))
    detached, _, _ = observe('detached', lambda r: r[0] > grouped[0] and r[1] == view
                             and r[2:4] != (tx, ty) and not entries(tabs, r[0])
                             and (target_view,tx,ty,tw,th) in entries(visible, r[0])
                             and any(entry[0] == view for entry in entries(close_controls, r[0])))
    _, cx, cy, cw, ch = next(entry for entry in entries(close_controls, detached[0]) if entry[0] == view)
    prior = len(progress())
    move(cx + cw//2, cy + ch//2)
    button(True)
    button(False)
    barrier = re.compile(rf'shell-closed view={view} proof=1\b')
    closed, _, _ = observe('closed', lambda r: r[0] > detached[0] and r[1] == target_view
                           and all(entry[0] != view for entry in entries(visible, r[0]))
                           and barrier.search(progress()[prior:]))
    import csv
    import io

    applets = re.compile(layout.pattern.replace('shell-presented', 'shell-applet').replace('view=', 'target='))
    popup = re.compile(layout.pattern.replace('shell-presented', 'shell-popup'))
    def click(px, py):
        move(px, py)
        button(True)
        button(False)

    def open_applet(target):
        _, ax, ay, aw, ah = next(entry for entry in entries(applets, closed[0]) if entry[0] == target)
        offset = len(progress())
        click(ax+aw//2, ay+ah//2)
        return offset

    visible_menu = None

    def read_popup(stage, offset, accept):
        nonlocal visible_menu
        previous = None
        while time.monotonic() < deadline:
            reports = popup.findall(progress()[offset:])
            if reports:
                _, popup_view, left, top, pw, ph = map(int, reports[-1])
                sw, sh, pixels = capture()
                region = Image.frombytes('RGB', (sw, sh), pixels).crop((left, top, left+pw, top+ph))
                data = region.tobytes()
                if previous != data:
                    previous = data
                    path = directory / f'applet-{stage}.png'
                    region.save(path)
                    from PIL import ImageOps
                    ocr_input = io.BytesIO()
                    ImageOps.invert(region.convert('L')).resize((pw*3, ph*3)).save(ocr_input, 'PNG')
                    tsv = subprocess.check_output(['tesseract', 'stdin', 'stdout', '--psm', '11', 'tsv'],
                        input=ocr_input.getvalue(),
                        stderr=subprocess.DEVNULL, timeout=max(1, deadline-time.monotonic())).decode()
                    (directory / f'applet-{stage}.tsv').write_text(tsv)
                    words = [(r['text'].strip(), left+int(r['left'])//3, top+int(r['top'])//3,
                              (int(r['width'])+2)//3, (int(r['height'])+2)//3) for r in csv.DictReader(
                                  io.StringIO(tsv), delimiter='\t') if r['text'].strip()]
                    result = accept(words)
                    if result is not None:
                        visible_menu = popup_view
                        return result
            time.sleep(.15)
        raise TimeoutError(f'expected visible applet state {stage}')

    def close_menu():
        mark = len(progress())
        chord('esc')
        while time.monotonic() < deadline:
            transcript = progress()[mark:]
            frames = applets.findall(transcript)
            if frames:
                frame = frames[-1][0]
                if all(int(view) != visible_menu for number, view, *_ in popup.findall(transcript)
                       if number == frame):
                    return
            time.sleep(.05)
        raise TimeoutError(f'menu {visible_menu} was still visible after Escape')

    sound = open_applet(2)
    volume = read_popup('sound', sound, lambda words: next((w for w in words
        if re.fullmatch(r'\d+%', w[0]) and any(t[0].lower() == 'output' for t in words)), None))
    percent, px, py, _, ph = volume
    # The percentage labels the range on the next row. Locate its painted
    # track/thumb below the text instead of clicking the percentage itself.
    sw, sh, pixels = capture()
    scanout = Image.frombytes('RGB', (sw, sh), pixels)
    _, _, left, top, pw, height_popup = map(int, popup.findall(progress()[sound:])[-1])
    rows = range(py + ph + 1, min(top + height_popup, py + ph + 32))
    track_y = max(rows, key=lambda yy: sum(min(scanout.getpixel((xx, yy))) > 180
                                           for xx in range(left + 48, left + pw - 12)))
    target_x = left + pw * (1 if int(percent[:-1]) > 50 else 3) // 4
    click(target_x, track_y)
    original_level = int(percent[:-1])
    def rendered_volume(words):
        if any(t[0].lower() == 'output' for t in words):
            return next((int(w[0][:-1]) for w in words if re.fullmatch(r'\d+%', w[0])), None)
        return None

    def adjusted_volume(words):
        value = rendered_volume(words)
        return value if value != original_level else None

    # Reopening creates a new trusted document initialized from the OS mixer.
    # This also distinguishes a committed write from the slider's optimistic label.
    read_popup('adjusted', sound, adjusted_volume)
    close_menu()
    reopened = open_applet(2)
    level = read_popup('adjusted-reopened', reopened, adjusted_volume)
    # The thumb is bright in the initial scanout, including when its value is
    # zero. Its center is the exact restoration target for any starting level.
    bright = [(xx, yy) for yy in range(track_y - 6, track_y + 7)
              for xx in range(left + 48, left + pw - 12) if min(scanout.getpixel((xx, yy))) > 180]
    outer = [xx for xx, yy in bright if abs(yy - track_y) >= 4]
    if not outer:
        raise ValueError('Sound slider thumb was missing from the original scanout')
    click((min(outer) + max(outer)) // 2, track_y)
    read_popup('restored', reopened, lambda words: rendered_volume(words) == original_level or None)
    close_menu()
    resources = open_applet(3)
    ram = read_popup('resources', resources, lambda words: next((w for w in words if w[0].casefold() == 'ram'
        and any(t[0].casefold() == 'cpu' for t in words)
        and re.search(r'\d\s*(?:GiB|MiB)\b', ' '.join(t[0] for t in words), re.I)), None))
    _, rx, ry, rw, rh = ram
    click(rx+rw//2, ry+rh//2)
    read_popup('memory', resources, lambda words: True if {'managed','available'} <= {t[0].casefold() for t in words}
               and any(re.search(r'GiB|MiB', t[0]) for t in words) else None)
    chord('esc')
    read_popup('resources-back', resources, lambda words: True if any(w[0].casefold() == 'cpu' for w in words) else None)
    close_menu()
    placements = {}
    area_height = height-panel
    for slot, mode, expected_bounds in (
            (3, 'full', (0, 0, width, area_height)),
            (4, 'thirds', (gap, gap, width-2*gap, (area_height-gap)//3-gap))):
        chord('meta_l', str(slot))
        mark = len(progress())
        chord('meta_l', 'k')
        read_popup(mode+'-launcher', mark, lambda words: True if any(
            'search' in w[0].lower() for w in words) else None)
        for letter in 'acceptance':
            chord(letter)
        # Reuse the scanout OCR path, including the popup's measured origin.
        read_popup(mode+'-results', mark, lambda words: True if any(
            'acceptance' in w[0].lower() for w in words) else None)
        chord('ret')
        placed, _, _ = observe(mode, lambda r: r[0] > closed[0] and r[1] != target_view
                               and r[2:] == expected_bounds and entries(close_controls, r[0]))
        placements[mode] = {'geometry': placed}
        _, bx, by, bw, bh = entries(close_controls, placed[0])[0]
        close_mark = len(progress())
        click(bx+bw//2, by+bh//2)
        receipt = re.compile(rf'shell-closed view={placed[1]} proof=1\b')
        rejected = re.compile(r'SurfacePointer .*kind: 0,.*Rejected\(2\)')
        attempt_mark = close_mark
        while time.monotonic() < deadline and not receipt.search(progress()[mark:]):
            # A document title update can briefly advance the header configure
            # generation between hit-test and pointer-down; retry once it settles.
            if rejected.search(progress()[attempt_mark:]):
                time.sleep(.2)
                attempt_mark = len(progress())
                click(bx+bw//2, by+bh//2)
            time.sleep(.05)
        if not receipt.search(progress()[mark:]):
            raise TimeoutError(f'{mode} document failed retirement')
        while time.monotonic() < deadline:
            if re.search(r'shell-empty frame=', progress()[close_mark:]):
                break
            time.sleep(.05)
        else:
            raise TimeoutError(f'{mode} workspace still has a visible window')
        sw, sh, pixels = capture()
        backdrop = Image.frombytes('RGB', (sw, sh), pixels)
        backdrop.save(directory / f'{mode}-backdrop.png')
        with Image.open(directory / f'drag-{mode}.ppm') as painted:
            placements[mode]['corner_pixels'] = check_group_corners(painted, backdrop, expected_bounds)
    with Image.open(directory/'full-backdrop.png') as forest, Image.open(directory/'thirds-backdrop.png') as folds:
        from PIL import ImageChops, ImageStat
        sample = (width//4, height//4, 3*width//4, 3*height//4)
        difference = ImageChops.difference(forest.crop(sample), folds.crop(sample))
        if min(ImageStat.Stat(difference).mean) < 5:
            raise ValueError('workspace wallpaper override did not change the displayed backdrop')
    chord('meta_l', '1')
    return dict(view=view, before=initial, moving=moved, cancelled=restored, snapped_right=snapped,
                grouped=grouped, tab_scanout_samples=samples, detached=detached, closed=closed, stopped_fifo=True, volume_before=int(percent[:-1]), volume_after=level, resources_memory=True, opening_modes=placements, receiving_view=target_view)
