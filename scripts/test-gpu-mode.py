#!/usr/bin/env python3
"""Replay a frozen GPU launch, request VNC modes, verify fenced real scanout.
Usage: test-gpu-mode.py BOOT_EVIDENCE NEW_IGNORED_OUTPUT [--target x86_64]
Requires a completed explicit gpu invocation; default target remains ARM/KVM.
Uses private unix sockets, pristine pinned VARS and512MiB/oneCPU.
"""
import argparse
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
fresh_arm_vars = _firmware.fresh_arm_vars

def validate_launch(args,target):
    expected={'aarch64':('kvm','virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off'),
              'x86_64':('tcg','pc-q35-8.2,acpi=on')}
    if target not in expected or Path(args[0]).name!=f'qemu-system-{target}':
        raise ValueError('GPU replay target differs from executable')
    accel,machine=expected[target]
    cpu='host' if target=='aarch64' else 'Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce'
    for key,value in [('-accel',accel),('-machine',machine),('-cpu',cpu),('-m','512M'),('-smp','4')]:
        if args.count(key)!=1 or args.index(key)+1>=len(args) or args[args.index(key)+1]!=value:
            raise ValueError(f'GPU replay changed {key}')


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
    parser=argparse.ArgumentParser();parser.add_argument('boot',type=Path);parser.add_argument('out',type=Path)
    parser.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64');options=parser.parse_args()
    boot,out=options.boot.resolve(),options.out.resolve()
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
    validate_launch(args,options.target)
    for i, arg in enumerate(args):
        if 'if=pflash' in arg and 'readonly=on' not in arg:
            source = arg.split('file=', 1)[1]
            fresh= fresh_arm_vars if options.target=='aarch64' else _firmware.fresh_x86_vars
            fresh(boot, out/'VARS.fd')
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
                    wait_marker(out/'serial.log','DISPLAY ready')
                    with connect(vnc_path, process) as vnc:
                        assert exact(vnc,12)==b'RFB 003.008\n'
                        vnc.sendall(b'RFB 003.008\n')
                        security=exact(vnc, exact(vnc,1)[0]); assert 1 in security
                        vnc.sendall(b'\x01'); assert exact(vnc,4)==b'\0'*4
                        vnc.sendall(b'\x01')
                        header=exact(vnc,24); exact(vnc,struct.unpack('>I',header[20:])[0])
                        vnc.sendall(struct.pack('>BBHi',2,0,1,-308)) # ExtendedDesktopSize
                        results=[]
                        for width,height in [(800,600),(1280,720),(640,480),(1024,768)]:
                            start=time.monotonic_ns()
                            vnc.sendall(struct.pack('>BBHHBBIHHHHI',251,0,width,height,1,0,0,0,0,width,height,0))
                            wait_marker(out/'serial.log',f'GPU mode width={width} height={height} fenced=complete')
                            path=out/f'{width}x{height}.ppm'
                            call('screendump',{'filename':str(path)})
                            data=path.read_bytes(); fields=data.split(b'\n',3)
                            assert fields[:3]==[b'P6',f'{width} {height}'.encode(),b'255'],fields[:3]
                            assert fields[3]==bytes([40,80,120])*(width*height), 'rendered pixels differ'
                            results.append({'width':width,'height':height,'request_to_checked_ns':time.monotonic_ns()-start})
                        (out/'results.json').write_text(json.dumps(results,indent=2)+'\n')
                    call('quit')
                    assert process.wait(timeout=10)==0
                    transcript.close()
            finally:
                if process.poll() is None:
                    process.kill(); process.wait()
    print(f'PASS: four real {options.target} mode switches and exact rendered pixels: {out}')


if __name__ == '__main__':
    main()
