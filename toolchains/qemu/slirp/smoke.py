"""Spark2-only finite paused QMP startup: no disks, firmware execution or guest."""
import json, pathlib, socket, subprocess, sys, tempfile, time
assert socket.gethostname().split('.')[0] == 'spark-a862'
root = pathlib.Path(sys.argv[1])
old = pathlib.Path('/home/crab/qemu-tsc-deadline-invtsc')
cpu = 'Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,rdrand=on,enforce'
def args(r):
    return [str(r/'build/qemu-system-x86_64'), '-L', str(r/'src/qemu-8.2.2/pc-bios'),
            '-machine', 'pc-q35-8.2', '-accel', 'tcg', '-cpu', cpu, '-smp', '1', '-m', '512M',
            '-S', '-nodefaults', '-display', 'none', '-serial', 'none', '-monitor', 'none',
            '-netdev', 'user,id=net0', '-device',
            'virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=']
red = subprocess.run(args(old), capture_output=True, text=True, timeout=15)
print('BASELINE', json.dumps({'argv': args(old), 'returncode': red.returncode, 'stderr': red.stderr}), flush=True)
assert red.returncode != 0 and 'network backend' in red.stderr and 'not compiled' in red.stderr
with tempfile.TemporaryDirectory(prefix='qemu-slirp-') as tmp:
    sock = pathlib.Path(tmp)/'qmp.sock'
    cmd = args(root) + ['-qmp', f'unix:{sock},server=on,wait=off']
    print('CANDIDATE argv', json.dumps(cmd), flush=True)
    with (root/'proof/smoke-stderr.log').open('w') as err:
        p = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=err)
        try:
            deadline = time.monotonic() + 15
            while not sock.exists():
                assert p.poll() is None, f'QEMU exited {p.returncode}'
                assert time.monotonic() < deadline, 'startup timeout'
                time.sleep(.05)
            with socket.socket(socket.AF_UNIX) as s:
                s.settimeout(10)
                s.connect(str(sock))
                f = s.makefile('rwb', buffering=0)
                print('GREETING', f.readline().decode().strip(), flush=True)
                def qmp(name, arguments=None):
                    request = {'execute': name, 'id': name}
                    if arguments is not None:
                        request['arguments'] = arguments
                    f.write(json.dumps(request).encode() + b'\n')
                    for _ in range(20):
                        line = f.readline()
                        assert line, 'QMP EOF'
                        response = json.loads(line)
                        print('QMP', json.dumps(response), flush=True)
                        if response.get('id') == name:
                            assert 'error' not in response, response
                            return response['return']
                    raise AssertionError('QMP response limit')
                qmp('qmp_capabilities')
                status = qmp('query-status')
                assert status['running'] is False and status['status'] == 'prelaunch'
                network = qmp('human-monitor-command', {'command-line': 'info network'})
                assert 'net0' in network and 'type=user' in network
                usernet = qmp('human-monitor-command', {'command-line': 'info usernet'})
                assert 'net0' in usernet
                qmp('query-pci')
                qmp('quit')
            assert p.wait(timeout=10) == 0
        finally:
            if p.poll() is None:
                p.kill()
                p.wait(timeout=5)
print('PASS: exact v3 CPU + actual user netdev + modern virtio-net; paused throughout; QMP quit; no guest image')
