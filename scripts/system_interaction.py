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
