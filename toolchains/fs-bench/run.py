#!/usr/bin/env python3
"""Run the filesystem workload in a disposable KVM guest on Spark3."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import time
from results import from_archive

BASE = Path('/home/crab/Projects/AluminOS-linux-comparison')

def digest(path):
    with open(path, 'rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--timeout', type=int, default=1800)
    args = parser.parse_args()
    assert os.uname().machine == 'aarch64' and Path('/dev/kvm').exists()
    root = Path.cwd()
    run = root / 'target/xtask/logs' / f'run-{time.time_ns()}-{os.getpid()}'
    run.mkdir(parents=True)
    os.chmod(run, 0o700)
    print(f'Invocation: {run}', flush=True)
    for name in ('run.py', 'guest.py', 'results.py'):
        shutil.copy2(root / 'toolchains/fs-bench' / name, run / name)
    build = run / 'build'
    build.mkdir()
    pins = json.loads((BASE / 'evidence/provenance.json').read_text())
    contract = json.loads((BASE / 'evidence/command-build.json').read_text())
    qemu = contract['argv'][0]
    assert digest(qemu) == pins['qemu_sha256']
    assert digest('/home/crab/qemu-arm-net/sysroot/usr/lib/aarch64-linux-gnu/libslirp.so.0.4.0') == pins['slirp_sha256']
    for name in ['firmware/CODE.fd', 'run/seed.iso']:
        assert digest(BASE / name) == pins['artifacts'][name]
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 2244))
    def command(argv, **kw):
        return subprocess.run(list(map(str, argv)), check=True, **kw)
    previous = os.environ.get('ALUMINOS_FS_BENCH_RESUME')
    backing = BASE / 'run'
    if previous:
        previous = Path(previous).resolve(strict=True)
        assert previous.parent == run.parent and previous.name.startswith('run-')
        backing = previous / 'build'
        assert not (backing / 'qemu.pid').exists(), 'resume requires a stopped VM'
        (run / 'resumed-from.txt').write_text(str(previous) + '\n')
    command(['qemu-img', 'create', '-f', 'qcow2', '-F', 'qcow2', '-b', backing / 'root.qcow2', build / 'root.qcow2'])
    shutil.copy2(backing / 'VARS.fd', build / 'VARS.fd')
    if previous:
        (build / 'scratch.raw').symlink_to(backing / 'scratch.raw')
    else:
        command(['fallocate', '-l', '64G', build / 'scratch.raw'])
    argv = []
    for value in contract['argv']:
        value = value.replace('32768M', '8192M')
        if value == '8':
            value = '4'
        value = value.replace('127.0.0.1:2233', '127.0.0.1:2244')
        for name in ['root.qcow2', 'VARS.fd', 'qemu.pid', 'qmp.sock', 'serial.log']:
            value = value.replace(str(BASE / 'run' / name), str(build / name))
        if value.startswith('unix:'):
            value = 'unix:qmp.sock,server=on,wait=off'
        argv.append(value)
    argv += ['-S', '-drive', f'if=none,id=scratch,file={build}/scratch.raw,format=raw,cache=none,aio=threads,discard=ignore',
             '-device', 'virtio-blk-pci,drive=scratch,serial=aluminos-fs-bench,disable-legacy=on,disable-modern=off']
    assert set(range(5, 10)) <= os.sched_getaffinity(0)
    argv = ['taskset', '-c', '9', *argv]
    env = os.environ | contract['environment']
    (run / 'command.json').write_text(json.dumps({'argv': argv, 'environment': contract['environment'], 'host': os.uname().nodename}, indent=2))
    ssh = ['ssh', '-i', str(BASE / 'private/id_ed25519'), '-p', '2244', '-o', 'BatchMode=yes', '-o', 'IdentitiesOnly=yes',
           '-o', 'StrictHostKeyChecking=accept-new', '-o', f'UserKnownHostsFile={build}/known_hosts', '-o', 'ConnectTimeout=3', 'aluminos@127.0.0.1']
    launched = False
    try:
        with (run / 'qemu.log').open('w') as log:
            command(argv, cwd=build, env=env, stdout=log, stderr=subprocess.STDOUT)
        launched = True
        with socket.socket(socket.AF_UNIX) as sock:
            # Relative socket address avoids sockaddr_un's path length limit.
            os.chdir(build)
            try:
                sock.connect('qmp.sock')
            finally:
                os.chdir(root)
            sock.settimeout(10)
            wire = sock.makefile('rwb', buffering=0)
            json.loads(wire.readline())
            def qmp(name):
                wire.write((json.dumps({'execute': name, 'id': name}) + '\n').encode())
                while True:
                    reply = json.loads(wire.readline())
                    if reply.get('id') == name:
                        return reply['return']
            qmp('qmp_capabilities')
            cpus = qmp('query-cpus-fast')
            assert len(cpus) == 4 and qmp('query-kvm')['enabled']
            for cpu in cpus:
                os.sched_setaffinity(cpu['thread-id'], {5 + cpu['cpu-index']})
            (run / 'vcpu-affinity.json').write_text(json.dumps(cpus, indent=2))
            qmp('cont')
        deadline = time.monotonic() + 90
        while subprocess.run(ssh + ['true'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode:
            if time.monotonic() > deadline:
                raise TimeoutError('Linux SSH boot; inspect build/serial.log')
            time.sleep(1)
        source = (root / 'toolchains/fs-bench/guest.py').read_bytes()
        command(ssh + ['cat > /tmp/fs-bench.py'], input=source)
        with (run / 'guest.log').open('w') as log:
            command(ssh + ['sudo -n python3 -u /tmp/fs-bench.py'], stdout=log, stderr=subprocess.STDOUT, timeout=args.timeout)
    finally:
        if launched:
            with (run / 'results.tar').open('wb') as out:
                subprocess.run(ssh + ['sudo -n tar -C /var/tmp/fs-bench-results -cf - .'], stdout=out, stderr=subprocess.DEVNULL, timeout=30)
            subprocess.run(ssh + ['sudo -n poweroff'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10)
            pidfile = build / 'qemu.pid'
            deadline = time.monotonic() + 30
            while pidfile.exists() and time.monotonic() < deadline:
                time.sleep(.5)
            if pidfile.exists():
                pid = int(pidfile.read_text())
                cmdline = Path(f'/proc/{pid}/cmdline')
                if cmdline.exists() and str(build / 'root.qcow2').encode() in cmdline.read_bytes():
                    os.kill(pid, 15)
            shutil.copy2(build / 'serial.log', run / 'serial.log')
    summary = from_archive(run / 'results.tar')
    (run / 'summary.json').write_text(json.dumps(summary, indent=2))
    print(f'Filesystem benchmark completed: {run}', flush=True)

if __name__ == '__main__':
    main()
