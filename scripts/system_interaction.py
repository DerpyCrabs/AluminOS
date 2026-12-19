"""Shared pixel/input oracle, independent of CPU ABI and scanout transport."""
import json
import time
import re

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


def exercise(qmp, capture, directory, deadline, progress):
    """Open Start with a pointer, then dismiss the rendered launcher with Escape."""
    import usb_input

    def observe(stage, popups, after, baseline=None):
        stage_deadline = min(deadline, time.monotonic() + 20) if after else deadline
        while time.monotonic() < stage_deadline:
            text = progress()
            reports = re.findall(r'desktop-presented frame=(\d+) width=(\d+) height=(\d+) popups=(\d+)', text)
            launchers = re.findall(r'desktop-launcher x=(\d+) y=(\d+)', text)
            if reports and launchers:
                frame, width, height, count = map(int, reports[-1])
                x, y = map(int, launchers[-1])
                if frame > after and count == popups and 0 <= x < width and 0 <= y < height:
                    # Passthrough GPUs expose completed layouts here. Their
                    # immutable scanouts are read back through QMP after retirement.
                    if capture is None:
                        return frame, None, (x, y, width, height)
                    w, h, pixels = capture()
                    if (w, h) == (width, height) and len(pixels) == w*h*3:
                        sample = pixels[::48]
                        if baseline is None:
                            ready = len(set(sample)) > 16
                        else:
                            changed = sum(a != b for a,b in zip(sample, baseline))
                            ready = changed > 2000 if popups else changed < 1000
                        if ready:
                            (directory/f'interaction-{stage}.ppm').write_bytes(f'P6\n{w} {h}\n255\n'.encode()+pixels)
                            return frame, sample, (x, y, w, h)
            time.sleep(.04)
        raise TimeoutError(f'desktop scanout did not reach {stage}')

    frame, baseline, (x,y,width,height) = observe('desktop', 0, 0)
    if usb_input.enabled():
        usb_input.move(qmp, x, y, width, height)
    else:
        qmp.call('input-send-event', {'events': [
            {'type':'abs','data':{'axis':'x','value':round(x*32767/(width-1))}},
            {'type':'abs','data':{'axis':'y','value':round(y*32767/(height-1))}},
        ]})
    for down in (True, False):
        if usb_input.enabled():
            usb_input.pointer_button(qmp,'left',down,deadline,progress)
        else:
            qmp.call('input-send-event', {'events': [
                {'type':'btn','data':{'down':down,'button':'left'}}]})
    frame, _, _ = observe('launcher', 1, frame, baseline)
    for down in (True, False):
        qmp.call('input-send-event', {'events': [
            {'type':'key','data':{'down':down,'key':{'type':'qcode','data':'esc'}}}]})
    observe('dismissed', 0, frame, baseline)
    receipt = dict(verified=True, pointer=True, keyboard=True, rendered_states=3)
    (directory/'interaction.json').write_text(json.dumps(receipt, indent=2)+'\n')
    return receipt
