"""Shared pixel/input oracle, independent of CPU ABI and scanout transport."""
import json
import time

COLORS = ((41, 91, 137), (47, 151, 89), (131, 61, 157))


def button_center(image, color):
    width, height, pixels = image
    if min(width, height) <= 0 or len(pixels) != width*height*3:
        raise ValueError('invalid RGB scanout')
    needle = bytes(color)
    left, top, right, bottom, count, offset = width, height, 0, 0, 0, 0
    while (offset := pixels.find(needle, offset)) >= 0:
        if offset % 3 == 0:
            y, x = divmod(offset//3, width)
            left, right = min(left, x), max(right, x+1)
            top, bottom = min(top, y), max(bottom, y+1)
            count += 1
        offset += 3
    if count < 6000 or right-left < 160 or bottom-top < 40 or count*2 < (right-left)*(bottom-top):
        raise ValueError('expected rendered button is absent or malformed')
    return (left+right)//2, (top+bottom)//2


def exercise(qmp, capture, directory, nonce, deadline, progress=lambda: None):
    def wait_color(index):
        while time.monotonic() < deadline:
            progress()
            image = capture()
            try: center = button_center(image, COLORS[index])
            except ValueError:
                time.sleep(.05)
                continue
            width, height, pixels = image
            (directory/f'interaction-{index}.ppm').write_bytes(f'P6\n{width} {height}\n255\n'.encode()+pixels)
            return center, (width, height)
        raise TimeoutError(f'rendered interaction state {index} never appeared')
    (x, y), (width, height) = wait_color(0)
    import usb_input
    if usb_input.enabled():
        usb_input.move(qmp, x, y, width, height)
    else:
        qmp.call('input-send-event', {'events': [
            {'type':'abs','data':{'axis':'x','value':round(x*32767/(width-1))}},
            {'type':'abs','data':{'axis':'y','value':round(y*32767/(height-1))}},
        ]})
    # Each QMP packet produces its own device SYN. Press and release in one
    # packet can collapse into a single final state before the guest sees it.
    for down in (True, False):
        if usb_input.enabled(): usb_input.pointer_button(qmp,'left',down,deadline,progress)
        else: qmp.call('input-send-event', {'events': [
            {'type':'btn','data':{'down':down,'button':'left'}}]})
    wait_color(1)
    for down in (True, False):
        qmp.call('input-send-event', {'events': [
            {'type':'key','data':{'down':down,'key':{'type':'qcode','data':'spc'}}}]})
    wait_color(2)
    result = directory/'https/system-runner-result.json'
    while time.monotonic() < deadline:
        progress()
        if result.exists() and json.loads(result.read_text()) == {'nonce':nonce, 'clicks':2}:
            receipt = dict(verified=True, pointer=True, keyboard=True, javascript=True,
                           https=True, rendered_states=3)
            (directory/'interaction.json').write_text(json.dumps(receipt, indent=2)+'\n')
            return receipt
        time.sleep(.02)
    raise TimeoutError('input did not produce the authenticated HTTPS result')


def exercise_derpbird_split(qmp, capture, directory, deadline, progress):
    qmp.call('send-key', {'keys': [{'type':'qcode','data':key} for key in ('ctrl','l')]})
    left = bytes.fromhex('187d77') * 48
    right = bytes.fromhex('9c5341') * 48
    while time.monotonic() < deadline:
        progress()
        width, height, pixels = capture()
        matching = 0
        for y in range(height):
            row = pixels[y*width*3:(y+1)*width*3]
            a, b = row.find(left), row.find(right)
            if 0 <= a < b and a % 3 == b % 3 == 0:
                matching += 1
        if matching >= 64:
            try:
                x, y = button_center((width, height, pixels), (174, 151, 83))
            except ValueError:
                time.sleep(.05)
                continue
            (directory/'derpbird-split.ppm').write_bytes(f'P6\n{width} {height}\n255\n'.encode() + pixels)
            import usb_input
            if usb_input.enabled():
                usb_input.move(qmp,x,y,width,height)
            else:
                qmp.call('input-send-event', {'events': [
                    {'type':'abs','data':{'axis':'x','value':round(x*32767/(width-1))}},
                    {'type':'abs','data':{'axis':'y','value':round(y*32767/(height-1))}},
                ]})
            for down in (True,False):
                if usb_input.enabled():
                    usb_input.pointer_button(qmp,'left',down,deadline,progress)
                else:
                    qmp.call('input-send-event', {'events':[{'type':'btn','data':{'down':down,'button':'left'}}]})
            return {'matching_rows': matching, 'scanout': 'derpbird-split.ppm'}
        time.sleep(.05)
    raise TimeoutError('DerpBird did not render both HTTPS panes side by side')

def capture_derpbird_inspector(capture, directory, deadline, progress):
    # Compare against this boot's split frame so pre-existing chrome cannot satisfy the oracle.
    from oracle import parse_ppm
    _, _, before = parse_ppm((directory/'derpbird-split.ppm').read_bytes())
    background = bytes.fromhex('202224')
    underline = bytes.fromhex('9cbaad') * 24
    selected_tab = bytes.fromhex('2b3330') * 24
    baseline = before.count(background)
    while time.monotonic() < deadline:
        progress()
        width, height, pixels = capture()
        stride = width * 3
        offset = pixels.find(underline, stride)
        while offset >= stride:
            if (offset % 3 == 0 and offset % stride + len(underline) <= stride
                    and pixels[offset-stride:offset-stride+len(selected_tab)] == selected_tab):
                break
            offset = pixels.find(underline, offset + 3)
        if offset >= stride and pixels.count(background) > baseline + 1024:
            path = directory/'derpbird-inspector.ppm'
            path.write_bytes(f'P6\n{width} {height}\n255\n'.encode() + pixels)
            return {'scanout': path.name}
        time.sleep(.05)
    raise TimeoutError('DevTools panel and active tab underline did not appear')


def verify_movie_audio(left, right):
    """Match the four-second 440 Hz, opposite-polarity AAC track at the PCM sink."""
    if len(left) != len(right):
        raise ValueError('H.264 fixture audio channel lengths differ')
    # Ignore backend silence before and after the stream. Count complete
    # 100 ms tone windows so a short click or the half-second WAV cannot pass.
    windows = 0
    size = 4800
    for start in range(0, len(left) - size + 1, size):
        channel = left[start:start + size]
        energy = sum(sample * sample for sample in channel)
        if energy < size * 100**2:
            continue
        crossings = sum(a <= 0 < b for a, b in zip(channel, channel[1:]))
        residual = sum((a + b)**2 for a, b in zip(channel, right[start:start + size]))
        if 43 <= crossings <= 45 and residual < energy * 0.01:
            windows += 1
    if not 37 <= windows <= 41:
        raise ValueError(f'Incomplete or incorrect H.264 fixture audio: {windows} matching tone windows')
    return {'rate': 48000, 'channels': 2, 'tone_hz': 440, 'matching_100ms_windows': windows}
