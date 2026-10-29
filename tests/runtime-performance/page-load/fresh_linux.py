#!/usr/bin/env python3
"""Graceful fresh-QEMU Linux4 lifecycle on Spark3; preserves disk and old logs."""
import argparse, hashlib, json, pathlib, platform, shutil, subprocess, time
from host_state import capture

VM = pathlib.Path('/home/crab/Projects/AluminOS-linux-comparison')
SUPPORT = pathlib.Path('/home/crab/Projects/AluminOS-smp-evidence')

def fresh(root, output, resume_shutdown=None):
    if platform.node() != 'spark-acb5':
        raise RuntimeError('Fresh Linux benchmark VM runs only on spark-3')
    output.mkdir()
    def run(args, name, timeout=30, check=True):
        with (output/name).open('w') as log:
            result = subprocess.run(args, stdout=log, stderr=subprocess.STDOUT, timeout=timeout)
        if check and result.returncode:
            raise RuntimeError(f'{name}: command exited {result.returncode}')
        return result
    def guest(command, name, **kw):
        return run([str(VM/'recipe/ssh.sh'), command], name, **kw)
    def qmp(command, name):
        run(['python3', str(SUPPORT/'qmp.py'), command], name)
    def alive(pid, start):
        try: stat = pathlib.Path(f'/proc/{pid}/stat').read_text().rsplit(')',1)[1].split()
        except FileNotFoundError: return False
        return stat[19] == start and stat[0] != 'Z'
    if resume_shutdown is not None:
        # Resume only the verified pre-launch phase of a retained attempt.
        # A timeout alone is never evidence that the old process has stopped.
        assert not (resume_shutdown/'launch.json').exists(), 'attempt already reached launch'
        assert (resume_shutdown/'poweroff.log').exists(), 'no retained poweroff attempt'
        old = json.loads((resume_shutdown/'old-backing.json').read_text())
        old_pid = int((resume_shutdown/'old-qemu.pid').read_text())
        assert old['pid'] == old_pid and old['host'] == platform.node()
        assert not alive(old_pid, old['starttime']), 'original VM is still alive'
        assert not (VM/'run/qemu.pid').exists(), 'another VM or stale pidfile needs inspection'
        assert not (VM/'run/qmp.sock').exists(), 'existing QMP socket needs inspection'
        assert b'reboot: Power down' in (VM/'run/serial.log').read_bytes(), 'shutdown not confirmed'
        for name in ('old-backing.json', 'old-qemu.pid', 'old-boot-id.txt', 'old-serial.log'):
            shutil.copyfile(resume_shutdown/name, output/name)
        (output/'resumed-from.txt').write_text(str(resume_shutdown)+'\n')
    else:
        old_pid = int((VM/'run/qemu.pid').read_text())
        old = capture(old_pid, output/'old-backing.json')
    assert str(VM/'run/root.qcow2') in ' '.join(old['command']), 'wrong VM disk'
    if resume_shutdown is None:
        for name in ('serial.log', 'qemu.pid'):
            shutil.copyfile(VM/'run'/name, output/('old-'+name))
        qmp('query-status', 'old-status.json')
        status = json.loads((output/'old-status.json').read_text())['status']
        if status == 'paused': qmp('cont', 'old-resume.json')
        elif status != 'running': raise RuntimeError(f'Unexpected old VM state: {status}')
        guest('cat /proc/sys/kernel/random/boot_id', 'old-boot-id.txt')
        # No force-kill fallback: a timeout leaves the original VM for diagnosis.
        guest('sudo systemctl poweroff', 'poweroff.log', check=False)
        deadline = time.monotonic()+60
        while alive(old_pid, old['starttime']):
            if time.monotonic() >= deadline: raise TimeoutError('graceful Linux poweroff')
            time.sleep(.2)
    shutil.copyfile(VM/'run/serial.log', output/'old-shutdown-serial.log')
    pidfile = VM/'run/qemu.pid'
    if pidfile.exists():
        assert int(pidfile.read_text()) == old_pid
        pidfile.unlink()
    launcher = SUPPORT/'launch.py'
    shutil.copyfile(launcher, output/'launcher.py')
    command = ['python3', str(launcher), '--profile', 'smp', '--linux-desktop',
               '--pinning', '5,6,7,8:9', '--affinity-helper', str(root/'xtask/qemu_affinity.py'),
               '--affinity-evidence', str(output/'affinity')]
    (output/'launch.json').write_text(json.dumps({'argv':command,
        'launcher_sha256':hashlib.sha256(launcher.read_bytes()).hexdigest()},indent=2)+'\n')
    run(command, 'launch.log', timeout=60)
    new_pid = int(pidfile.read_text())
    assert new_pid != old_pid
    deadline = time.monotonic()+180
    while True:
        result = guest('cat /proc/sys/kernel/random/boot_id', 'new-boot-id.txt', check=False, timeout=10)
        if result.returncode == 0: break
        if time.monotonic() >= deadline: raise TimeoutError('fresh Linux SSH readiness')
        time.sleep(1)
    assert (output/'old-boot-id.txt').read_text() != (output/'new-boot-id.txt').read_text()
    # Same fixture-only port translation as recipe/setup-guest.sh. Runtime
    # iptables state does not survive a fresh guest boot.
    guest('sudo iptables -t nat -C OUTPUT -d 10.0.2.2 -p tcp --dport 443 -j DNAT --to-destination 10.0.2.2:8443 '
          '2>/dev/null || sudo iptables -t nat -A OUTPUT -d 10.0.2.2 -p tcp --dport 443 -j DNAT --to-destination 10.0.2.2:8443',
          'fixture-route-setup.log')
    guest('sudo iptables-save', 'fixture-route.txt')
    guest('sh /home/aluminos/linux-comparison/runtime/start-desktop.sh', 'xorg-start.log')
    deadline = time.monotonic()+30
    while True:
        result = guest('env DISPLAY=:0 XAUTHORITY=/home/aluminos/linux-comparison/runtime/Xauthority xdpyinfo',
                       'xorg-ready.log', check=False)
        if result.returncode == 0: break
        if time.monotonic() >= deadline: raise TimeoutError('fresh Xorg readiness')
        time.sleep(.2)
    guest('sudo systemd-run --unit=aluminos-comparison-wm --uid=aluminos '
          '--setenv=DISPLAY=:0 --setenv=XAUTHORITY=/home/aluminos/linux-comparison/runtime/Xauthority '
          '/usr/bin/openbox --sm-disable', 'wm-start.log')
    # Match recipe/start-session.sh: Xorg's initial preferred mode is 1280x800.
    guest('env DISPLAY=:0 XAUTHORITY=/home/aluminos/linux-comparison/runtime/Xauthority '
          'xrandr --output Virtual-1 --mode 1024x768 --rate 60', 'display-setup.log')
    guest('env DISPLAY=:0 XAUTHORITY=/home/aluminos/linux-comparison/runtime/Xauthority '
          'xrandr --query', 'display-runtime.txt')
    assert 'current 1024 x 768' in (output/'display-runtime.txt').read_text()
    capture(new_pid, output/'new-backing.json')
    qmp('stop', 'new-paused.json')
    qmp('query-status', 'new-status.json')
    assert json.loads((output/'new-status.json').read_text())['status'] == 'paused'
    (output/'result.json').write_text(json.dumps({'fresh_qemu':True,'old_pid':old_pid,
        'new_pid':new_pid,'new_boot_id':(output/'new-boot-id.txt').read_text().strip(),
        'state':'paused','cpus':4,'ram_mib':8192,'disk_reset':False,
        'scope':'Fresh VM and guest page cache; host disk cache not flushed. No measured navigation.'},indent=2)+'\n')

if __name__ == '__main__':
    p=argparse.ArgumentParser();p.add_argument('--root',type=pathlib.Path,required=True)
    p.add_argument('--output',type=pathlib.Path,required=True)
    p.add_argument('--resume-shutdown',type=pathlib.Path,help='Retained pre-launch attempt whose original VM has now powered off')
    a=p.parse_args()
    fresh(a.root.resolve(),a.output.resolve(),a.resume_shutdown.resolve() if a.resume_shutdown else None)
