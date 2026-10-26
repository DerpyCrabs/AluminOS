"""Synthetic protocol fixture only: never guest-display acceptance evidence."""
import json, socket, sys, time
from pathlib import Path
mode, serial = sys.argv[1:3]
address = sys.argv[sys.argv.index('-qmp') + 1].removeprefix('unix:').split(',')[0]
with socket.socket(socket.AF_UNIX) as peer:
    peer.connect(address)
    reader = peer.makefile('rb')
    def send(value):
        peer.sendall(json.dumps(value).encode() + b'\n')
    send({'QMP': {}})
    assert json.loads(reader.readline())['execute'] == 'qmp_capabilities'
    send({'return': {}, 'id': 'caps'})
    assert json.loads(reader.readline())['execute'] == 'cont'
    send({'return': {}, 'id': 'start'})
    Path(serial).write_text('AluminOS: TEST PASS\n' if mode == 'no-ready' else 'AluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n')
    if mode == 'guest-shutdown':
        send({'event': 'SHUTDOWN', 'data': {'reason': 'guest-shutdown', 'guest': True}})
        sys.exit(0)
    if mode == 'reset':
        send({'event': 'RESET'})
    attempt = 0
    while True:
        command = json.loads(reader.readline())
        if command['execute'] == 'quit':
            send({'event': 'SHUTDOWN', 'data': {'reason': 'host-qmp-quit', 'guest': False}})
            if mode != 'quit-no-ack':
                send({'return': {}, 'id': command['id']})
            break
        assert command['execute'] == 'screendump'
        attempt += 1
        pixels = bytearray(1024 * 768 * 3)
        if attempt > 1 and mode != 'bad-pixels':
            for x,y,rgb in [(0,0,(24,28,38)), (120,124,(60,86,140)), (120,180,(225,231,240)), (460,252,(74,114,92)), (480,300,(238,241,246)), (420,220,(225,231,240)), (900,700,(24,28,38))]:
                offset = (y*1024+x)*3
                pixels[offset:offset+3] = bytes(rgb)
        Path(command['arguments']['filename']).write_bytes(b'P6\n1024 768\n255\n' + pixels)
        send({'return': {}, 'id': 'wrong' if mode == 'bad-id' else command['id']})
