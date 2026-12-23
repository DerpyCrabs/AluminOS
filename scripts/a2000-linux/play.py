"""Bounded input to one Cyberpunk test VM via its existing QMP connection."""
import json
import re
import socket
import time


class Controller:
    def __init__(self, out, qmp):
        self.out, self.qmp = out, qmp
        self.sample = 0
        self.finished = False
        self.path = out / 'play.sock'
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.sock.bind(str(self.path))
        self.path.chmod(0o600)
        self.sock.setblocking(False)

    def close(self):
        self.sock.close()
        self.path.unlink(missing_ok=True)

    def update(self, deadline):
        if self.finished:
            return
        try:
            data = self.sock.recv(257)
        except BlockingIOError:
            return
        if not self.sample or len(data) > 256:
            return
        for action in data.decode('ascii', 'replace').split():
            # A datagram can contain many long key holds. Return control
            # to the launcher's timeout check between individual actions.
            if self.finished or time.monotonic() >= deadline:
                break
            self.send(action)

    def send(self, action):
        if action == 'finish':
            (self.out / 'guest' / 'stop-play').touch(exist_ok=False)
            self.finished = True
        elif action == 'wheel':
            for _ in range(24):
                self.button('wheel-down')
                time.sleep(.025)
        elif action == 'click':
            self.button('left')
        elif match := re.fullmatch(r'([xy])(-?[1-9]\d{0,2})', action):
            axis, amount = match[1], int(match[2])
            while amount:
                step = min(12, max(-12, amount))
                self.events([dict(type='rel', data=dict(axis=axis, value=step))])
                amount -= step
                time.sleep(.025)
        elif match := re.fullmatch(r'([a-z]|ret|esc|up|down|left|right|spc|pgdn|pgup|end|home|tab|backspace)(?:-([1-9]\d{0,3}))?', action):
            hold = min(int(match[2] or 110), 2500)
            self.qmp.call('send-key', {'keys': [dict(type='qcode', data=match[1])], 'hold-time': hold})
            time.sleep(hold / 1000 + .09)
        else:
            return
        with (self.out / 'actions.jsonl').open('a') as log:
            print(json.dumps(dict(sample=self.sample, action=action, ns=time.monotonic_ns())), file=log)

    def events(self, events):
        self.qmp.call('input-send-event', {'events': events})

    def button(self, button):
        for down in (True, False):
            self.events([dict(type='btn', data=dict(button=button, down=down))])
            if down and button == 'left':
                time.sleep(.12)


def verify(serial, out, captures, distinct):
    from play_motion import measure
    guest = out / 'guest'
    if not (out / 'actions.jsonl').is_file():
        raise RuntimeError('No Cyberpunk gameplay input recorded')
    actions = [json.loads(line) for line in (out / 'actions.jsonl').read_text().splitlines()]
    frames = None
    for i, (a, b) in enumerate(zip(actions, actions[1:])):
        if not re.fullmatch(r'x[1-9]\d{0,2}', a['action']) or b['action'] != 'x-' + a['action'][1:]:
            continue
        if b['sample'] < a['sample'] + 2 or b['ns'] <= a['ns']:
            continue
        if frames is None:
            frames = {f['sample']: f for f in captures(serial, guest, a['sample'])}
        start, middle = frames.get(a['sample']), frames.get(b['sample'])
        if not start or not middle or not distinct(start, middle):
            continue
        for n in range(b['sample'] + 2, b['sample'] + 5):
            # A control recorded at sample n happened after that capture.
            if i + 2 < len(actions) and actions[i + 2]['sample'] < n:
                break
            last = frames.get(n)
            if not last or not distinct(middle, last):
                continue
            # Require GR completion and display progress during the actual
            # turn. Earlier activity in the intro does not qualify.
            window = serial.partition(f"GA106 VRAM frame={start['frame']} ")[2]
            window, end, _ = window.partition(f"GA106 VRAM frame={last['frame']} ")
            if (not end or 'GA106 KMS frame=' not in window or
                    not re.search(r'GA106 GR EXEC .*fence=0x[0-9a-f]+ verified', window)):
                continue
            sequence = [start, middle, last]
            try:
                motion = measure(*(guest / f"cyber-{f['sample']}.png" for f in sequence))
            except RuntimeError:
                continue
            return dict(camera=motion, scanout=sequence, actions=[a, b])
    raise RuntimeError('No verified reversible camera movement in KMS captures')
