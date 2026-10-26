"""Test-only QEMU peer: real Unix socket, fragmentation, queued exit events."""
import json
import socket
import sys
import time

mode = sys.argv[1]
address = sys.argv[sys.argv.index('-qmp') + 1].removeprefix('unix:').split(',')[0]
with socket.socket(socket.AF_UNIX) as peer:
    peer.connect(address)
    if mode == 'silent':
        time.sleep(10)
        sys.exit(0)
    if mode == 'truncated':
        peer.sendall(b'{"QMP":')
        sys.exit(0)
    if mode == 'malformed':
        peer.sendall(b'not JSON\n')
        sys.exit(0)
    greeting = b'{"QMP":{}}\r\n'
    peer.sendall(greeting[:4])
    time.sleep(0.02)
    peer.sendall(greeting[4:])
    reader = peer.makefile('rb')
    assert json.loads(reader.readline())['execute'] == 'qmp_capabilities'
    peer.sendall(b'{"return":{},"id":"caps"}\r\n')
    assert json.loads(reader.readline())['execute'] == 'cont'
    peer.sendall(b'{"event":"RESUME"}\n{"return":{},"id":"start"}\n')
    # One write immediately before process exit exercises queued-event draining.
    peer.sendall(json.dumps({'event': 'SHUTDOWN', 'data': {'reason': mode}}).encode() + b'\n')
