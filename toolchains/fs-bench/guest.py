#!/usr/bin/env python3
"""Destructive only to the dedicated, serial-identified benchmark disk."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time

OUT = Path('/var/tmp/fs-bench-results')
MOUNT = Path('/mnt/fs-bench')
REPO = Path('/var/tmp/fs-bench-source')
ENV = os.environ | {'PATH': '/opt/node/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin', 'CI': 'true', 'HOME': '/home/aluminos'}

def run(argv, cwd=None, user=False, **kw):
    if user:
        argv = ['runuser', '-u', 'aluminos', '--', 'env', 'PATH=' + ENV['PATH'], 'CI=true', *argv]
    return subprocess.run(list(map(str, argv)), cwd=cwd, env=ENV, check=True, **kw)

def capture(argv):
    return run(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout

def disk_path():
    link = Path('/dev/disk/by-id/virtio-aluminos-fs-bench')
    disk = link.resolve(strict=True)
    assert disk.name.startswith('vd') and disk.parent == Path('/dev')
    assert Path(f'/sys/block/{disk.name}/serial').read_text().strip() == 'aluminos-fs-bench'
    assert int(Path(f'/sys/block/{disk.name}/size').read_text()) * 512 == 64 * 1024**3
    mounts = json.loads(capture(['lsblk', '-J', '-o', 'PATH,MOUNTPOINTS', str(disk)]))
    device = mounts['blockdevices'][0]
    assert not device.get('children') and not any(device.get('mountpoints') or [])
    return disk

def timed(argv, cwd, label):
    with (OUT / (label + '.log')).open('w') as log:
        start = time.monotonic_ns()
        run(argv, cwd=cwd, user=True, stdout=log, stderr=subprocess.STDOUT, timeout=300)
        return (time.monotonic_ns() - start) / 1e9

def prepare():
    print('Preparing packages', flush=True)
    run(['systemctl', 'stop', 'apt-daily.timer', 'apt-daily-upgrade.timer'])
    run(['apt-get', 'update'])
    run(['apt-get', 'install', '-y', 'git', 'curl', 'xz-utils', 'xfsprogs', 'btrfs-progs', 'e2fsprogs'])
    archive = 'node-v22.11.0-linux-arm64.tar.xz'
    run(['curl', '-fL', '--retry', '2', '-o', '/tmp/' + archive, 'https://nodejs.org/dist/v22.11.0/' + archive])
    sums = capture(['curl', '-fsSL', 'https://nodejs.org/dist/v22.11.0/SHASUMS256.txt'])
    expected = next(line.split()[0] for line in sums.splitlines() if line.endswith('  ' + archive))
    assert hashlib.sha256(Path('/tmp/' + archive).read_bytes()).hexdigest() == expected
    Path('/opt/node').mkdir()
    run(['tar', '-xJf', '/tmp/' + archive, '--strip-components=1', '-C', '/opt/node'])
    run(['npm', 'install', '-g', 'pnpm@10.2.1'])
    run(['git', 'clone', '--depth=1', 'https://github.com/NullVoxPopuli/disk-perf-git-and-pnpm.git', str(REPO)])
    revision = '535aef76843fe52d6336604111708d884110a0e5'
    run(['git', '-C', str(REPO), 'fetch', '--depth=1', 'origin', revision])
    run(['git', '-C', str(REPO), 'checkout', '--detach', revision])
    run(['chown', '-R', 'aluminos:aluminos', str(REPO)])
    # Prime all packages outside timed regions. Subsequent installs must work offline.
    run(['pnpm', 'install', '--frozen-lockfile', '--store-dir', '/var/tmp/fs-bench-store'], cwd=REPO, user=True)
    versions = {name: capture(cmd) for name, cmd in {
        'kernel': ['uname', '-a'], 'cpu': ['lscpu'], 'memory': ['free', '-b'],
        'git': ['git', '--version'], 'node': ['node', '--version'], 'pnpm': ['pnpm', '--version'],
        'packages': ['dpkg-query', '-W', 'e2fsprogs', 'xfsprogs', 'btrfs-progs'],
        'revision': ['git', '-C', str(REPO), '-c', 'safe.directory=' + str(REPO), 'rev-parse', 'HEAD'],
    }.items()}
    versions['node_archive_sha256'] = expected
    versions['lock_sha256'] = hashlib.sha256((REPO / 'pnpm-lock.yaml').read_bytes()).hexdigest()
    (OUT / 'environment.json').write_text(json.dumps(versions, indent=2))
    run(['git', 'clean', '-Xfd'], cwd=REPO, user=True, stdout=subprocess.DEVNULL)
def unmount():
    # Lifecycle scripts may leave short-lived background children. Preserve
    # their identity and allow bounded quiescence; never use lazy unmount.
    deadline = time.monotonic() + 20
    while True:
        result = subprocess.run(['umount', str(MOUNT)], capture_output=True, text=True)
        if result.returncode == 0:
            return
        with (OUT / 'unmount-wait.log').open('a') as log:
            log.write(result.stderr)
            for proc in Path('/proc').glob('[0-9]*'):
                try:
                    if str(proc.joinpath('cwd').resolve()).startswith(str(MOUNT) + '/'):
                        log.write(f'{proc.name}: ' + proc.joinpath('cmdline').read_bytes().replace(b'\0', b' ').decode(errors='replace') + '\n')
                except (FileNotFoundError, PermissionError, ProcessLookupError):
                    pass
        if time.monotonic() > deadline:
            raise RuntimeError('scratch disk still busy; inspect unmount-wait.log')
        time.sleep(.5)

def main():
    OUT.mkdir(exist_ok=True)
    assert not (OUT / 'complete.json').exists(), 'already complete'
    disk = disk_path()
    if not (OUT / 'environment.json').exists():
        prepare()
    MOUNT.mkdir(exist_ok=True)
    rows = json.loads((OUT / 'results.json').read_text()) if (OUT / 'results.json').exists() else []
    for repetition in range(3):
        # Rotate order to distribute host drift and first-run effects.
        order = ['ext4', 'xfs', 'btrfs']
        order = order[repetition:] + order[:repetition]
        for fs in order:
            completed = [r for r in rows if r['fs'] == fs and r['repetition'] == repetition]
            if len(completed) == 4:
                print(f'Reusing completed {fs} repetition {repetition}', flush=True)
                continue
            assert not completed, 'partial filesystem batch needs explicit investigation'
            assert disk_path() == disk
            mkfs = {'ext4': ['mkfs.ext4', '-F', '-E', 'lazy_itable_init=0,lazy_journal_init=0,nodiscard'],
                    'xfs': ['mkfs.xfs', '-f', '-K'], 'btrfs': ['mkfs.btrfs', '-f', '-K']}[fs]
            run([*mkfs, str(disk)])
            run(['mount', '-o', 'nodiscard', str(disk), str(MOUNT)])
            try:
                run(['chown', 'aluminos:aluminos', str(MOUNT)])
                # Store and projects share the tested FS, preserving pnpm's normal import path.
                run(['cp', '-a', '/var/tmp/fs-bench-store', str(MOUNT / 'store')])
                (OUT / f'{fs}-{repetition}-mount.txt').write_text(capture(['findmnt', str(MOUNT)]))
                for i in range(4):
                    run(['cp', '-a', str(REPO), str(MOUNT / f'work{i}')])
                    run(['pnpm', 'install', '--offline', '--frozen-lockfile', '--store-dir', str(MOUNT / 'store')], cwd=MOUNT / f'work{i}', user=True, stdout=subprocess.DEVNULL)
                for workers in [1, 4]:
                    for operation in ['clean', 'install']:
                        os.sync()
                        label = f'{fs}-{repetition}-{workers}-{operation}'
                        def job(i):
                            cwd = MOUNT / f'work{i}'
                            cmd = ['sh', '-c', 'git clean -Xfd && git clean -fd'] if operation == 'clean' else ['pnpm', 'install', '--offline', '--frozen-lockfile', '--store-dir', str(MOUNT / 'store')]
                            return timed(cmd, cwd, f'{label}-{i}')
                        start = time.monotonic_ns()
                        with ThreadPoolExecutor(max_workers=workers) as pool:
                            durations = list(pool.map(job, range(workers)))
                        wall = (time.monotonic_ns() - start) / 1e9
                        sync_start = time.monotonic_ns()
                        os.sync()
                        row = dict(fs=fs, repetition=repetition, workers=workers, operation=operation,
                                   wall_seconds=wall, worker_seconds=durations, drain_seconds=(time.monotonic_ns()-sync_start)/1e9)
                        rows.append(row)
                        (OUT / 'results.json').write_text(json.dumps(rows, indent=2))
                        print(json.dumps(row), flush=True)
                (OUT / f'{fs}-{repetition}-space.txt').write_text(capture(['df', '-B1', str(MOUNT)]))
            finally:
                unmount()
    assert len(rows) == 36
    (OUT / 'complete.json').write_text(json.dumps({'passed': True, 'measurements': len(rows)}))

if __name__ == '__main__':
    main()
