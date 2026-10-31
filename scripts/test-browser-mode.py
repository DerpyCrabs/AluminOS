#!/usr/bin/env python3
"""Replay a frozen ARM browser GPU launch and verify output/viewport negotiation.
Usage: test-gpu-mode.py BOOT_EVIDENCE NEW_IGNORED_OUTPUT
Requires a completed cargo xtask run --target aarch64 --case gpu invocation.
Uses private unix sockets, a fresh firmware VARS copy and <=512MiB ARM/KVM.
"""
import json
from pathlib import Path
import shlex
import shutil
import socket
import struct
import subprocess
import sys
sys.dont_write_bytecode = True
import time
import importlib.util

_spec = importlib.util.spec_from_file_location('replay_firmware', Path(__file__).with_name('replay_firmware.py'))
_firmware = importlib.util.module_from_spec(_spec); _spec.loader.exec_module(_firmware)


def exact(sock, count):
    result = b''
    while len(result) < count:
        part = sock.recv(count-len(result))
        if not part:
            raise RuntimeError('VNC disconnected')
        result += part
    return result


def connect(path, process):
    until = time.monotonic()+15
    while time.monotonic() < until:
        if process.poll() is not None:
            raise RuntimeError(f'QEMU exited {process.returncode}')
        peer = socket.socket(socket.AF_UNIX)
        peer.settimeout(15)
        try:
            peer.connect(str(path))
            return peer
        except FileNotFoundError:
            peer.close()
            time.sleep(.02)
    raise TimeoutError(path)


def wait_marker(serial, marker):
    until = time.monotonic()+20
    while time.monotonic() < until:
        text = serial.read_text(errors='replace')
        if 'TEST FAIL' in text or 'panicked' in text:
            raise RuntimeError(text[-3000:])
        if marker in text:
            return
        time.sleep(.02)
    raise TimeoutError(marker)


def main():
    boot, out = (Path(arg).resolve() for arg in sys.argv[1:])
    if not any(part in ('target', 'artifacts') for part in out.parts):
        raise ValueError('output must be under target/ or artifacts/')
    out.mkdir(parents=True, exist_ok=False)
    args = shlex.split((boot/'command.txt').read_text())
    if args[0] == 'cd':
        assert args[2] == '&&'
        args = args[3:]
    while '-qmp' in args:
        index=args.index('-qmp'); del args[index:index+2]
    args=[arg for arg in args if arg != '-S']
    assert '-accel' in args and args[args.index('-accel')+1] == 'kvm'
    assert args[args.index('-m')+1] == '8192M'
    assert 'aarch64' in args[0]
    for i, arg in enumerate(args):
        if 'if=pflash' in arg and 'readonly=on' not in arg:
            source = arg.split('file=', 1)[1]
            _firmware.fresh_arm_vars(boot, out/'VARS.fd')
            args[i] = arg.replace(source, str(out/'VARS.fd'))
    qmp_path, vnc_path = out/'qmp.sock', out/'vnc.sock'
    # UNIX sockaddr_un is bounded. Output can be deeply nested in xtask paths.
    import tempfile
    with tempfile.TemporaryDirectory(prefix='aluminos-mode-') as sockets:
        qmp_path, vnc_path = Path(sockets)/'qmp', Path(sockets)/'vnc'
        args += ['-S', '-qmp', f'unix:{qmp_path},server=on,wait=off', '-vnc', f'unix:{vnc_path}']
        (out/'argv.json').write_text(json.dumps(args, indent=2)+'\n')
        with (out/'serial.log').open('wb') as serial, (out/'stderr.log').open('wb') as error:
            process = subprocess.Popen(args, stdout=serial, stderr=error, cwd=out)
            try:
                with connect(qmp_path, process) as qmp:
                    reader = qmp.makefile('rb')
                    transcript = (out/'qmp.jsonl').open('w')
                    def receive():
                        value=json.loads(reader.readline())
                        transcript.write(json.dumps(value)+'\n'); transcript.flush()
                        return value
                    assert 'QMP' in receive()
                    def call(name, arguments=None):
                        qmp.sendall(json.dumps({'execute':name,'arguments':arguments or {},'id':name}).encode()+b'\n')
                        while True:
                            value=receive()
                            if value.get('id')==name:
                                if 'error' in value: raise RuntimeError(value)
                                return value['return']
                    call('qmp_capabilities')
                    call('cont')
                    wait_marker(out/'serial.log','"readyState":"complete"')
                    with connect(vnc_path, process) as vnc:
                        assert exact(vnc,12)==b'RFB 003.008\n'
                        vnc.sendall(b'RFB 003.008\n')
                        security=exact(vnc, exact(vnc,1)[0]); assert 1 in security
                        vnc.sendall(b'\x01'); assert exact(vnc,4)==b'\0'*4
                        vnc.sendall(b'\x01')
                        header=exact(vnc,24); exact(vnc,struct.unpack('>I',header[20:])[0])
                        vnc.sendall(struct.pack('>BBHi',2,0,1,-308)) # ExtendedDesktopSize
                        results=[]
                        window_width,window_height=1024,768
                        for width,height in [(800,600),(1280,720),(640,480),(1024,768)]:
                            start=time.monotonic_ns()
                            vnc.sendall(struct.pack('>BBHHBBIHHHHI',251,0,width,height,1,0,0,0,0,width,height,0))
                            window_width=min(window_width,width);window_height=min(window_height,height)
                            wait_marker(out/'serial.log',f'output-mode width={width} height={height} viewport={window_width}x{window_height-36}')
                            wait_marker(out/'serial.log',f'surface-create view=1 width={window_width} height={window_height-36}')
                            # A fresh retained browser publication must follow the mode.
                            deadline=time.monotonic()+20
                            while time.monotonic()<deadline:
                                text=(out/'serial.log').read_text(errors='replace')
                                tail=text.split(f'output-mode width={width} height={height}',1)[-1]
                                if 'surface-scanout direct=true' in tail or 'surface-composition' in tail:
                                    break
                                time.sleep(.02)
                            else: raise TimeoutError('no browser publication after mode')
                            path=out/f'{width}x{height}.ppm'
                            call('screendump',{'filename':str(path)})
                            data=path.read_bytes(); fields=data.split(b'\n',3)
                            assert fields[:3]==[b'P6',f'{width} {height}'.encode(),b'255'],fields[:3]
                            pixels=fields[3]
                            assert len(pixels)==width*height*3
                            colors={pixels[y*width*3+x*3:y*width*3+x*3+3]
                                for y in range(40,min(window_height,400),3) for x in range(0,window_width,3)}
                            assert len(colors)>8,'browser body is not a rendered page'
                            if width>window_width:
                                n=(height//2*width+width-1)*3
                                assert pixels[n:n+3]==bytes([24,28,38]),'new output margin was not repainted'
                            results.append({'width':width,'height':height,'request_to_checked_ns':time.monotonic_ns()-start})
                        (out/'results.json').write_text(json.dumps(results,indent=2)+'\n')
                    call('quit')
                    assert process.wait(timeout=10)==0
                    transcript.close()
            finally:
                if process.poll() is None:
                    process.kill(); process.wait()
    print(f'PASS: four ARM/KVM browser output/viewport changes and rendered page checks: {out}')


if __name__ == '__main__':
    main()
