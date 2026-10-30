#!/usr/bin/env python3
"""Preserve the paused project Linux4 VM while restarting with host trace flags.

Retains migration state, original argv/affinity, and all QMP transcripts. Requires
an already paused VM; never resumes it. A failed save never quits the source.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import time
from qmp_client import QMP


def wait_for(function, timeout=60):
    deadline=time.monotonic()+timeout
    while time.monotonic()<deadline:
        value=function()
        if value is not None:return value
        time.sleep(.1)
    raise TimeoutError('VM transition timeout; retained state must be inspected')


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root',type=Path)
    args=parser.parse_args()
    root=args.root.resolve()
    pid=int((root/'run/qemu.pid').read_text())
    argv=[a.decode() for a in Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0') if a]
    assert argv[0]=='/home/crab/qemu-arm-net/build/qemu-system-aarch64'
    assert argv[argv.index('-smp')+1]=='4' and argv[argv.index('-m')+1]=='8192M'
    assert '-incoming' not in argv and '-trace' not in argv and '-daemonize' not in argv
    evidence=Path(tempfile.mkdtemp(prefix='input-latency-trace-',dir=root/'runtime'))
    print(evidence,flush=True)
    source=QMP(root/'run/qmp.sock',evidence/'source-qmp.jsonl')
    status=source.command('query-status');assert status['status']=='paused' and not status['running']
    cpus=source.command('query-cpus-fast')
    affinity={str(c['cpu-index']):sorted(os.sched_getaffinity(c['thread-id'])) for c in cpus}
    emulator=sorted(os.sched_getaffinity(pid))
    pins=json.loads((root/'evidence/provenance.json').read_text())
    assert hashlib.sha256(Path(argv[0]).read_bytes()).hexdigest()==pins['qemu_sha256']
    environment=dict(item.split('=',1) for item in Path(f'/proc/{pid}/environ').read_text().split('\0') if '=' in item)
    ld_path=environment.get('LD_LIBRARY_PATH','')
    original={'pid':pid,'argv':argv,'status':status,'vcpu_affinity':affinity,'emulator_affinity':emulator,'LD_LIBRARY_PATH':ld_path}
    (evidence/'original.json').write_text(json.dumps(original,indent=2)+'\n')
    shutil.copyfile(root/'run/serial.log',evidence/'original-serial.log')
    state=evidence/'paused.vmstate'
    source.command('migrate',{'uri':'exec:cat > '+shlex.quote(str(state))})
    def saved():
        value=source.command('query-migrate')
        if value.get('status') in ('failed','cancelled'):raise RuntimeError(value)
        return value if value.get('status')=='completed' else None
    saved_state=wait_for(saved)
    assert state.stat().st_size>0
    (evidence/'saved.json').write_text(json.dumps(saved_state,indent=2)+'\n')
    source.command('quit');source.close()
    wait_for(lambda: True if not Path(f'/proc/{pid}').exists() else None,15)
    # QEMU normally removes these. Remove only proven stale project endpoints.
    pidfile=root/'run/qemu.pid'
    if pidfile.exists():
        assert int(pidfile.read_text())==pid
        pidfile.unlink()
    socket=root/'run/qmp.sock'
    if socket.exists():socket.unlink()
    new=argv.copy()
    new[new.index('-serial')+1]='file:'+str(evidence/'restored-serial.log')
    new+=['-incoming','defer','-trace','enable=virtio_gpu_cmd_res_flush','-trace','enable=qmp_enter_input_send_event','-msg','timestamp=on','-D',str(evidence/'input-latency.trace')]
    (evidence/'restored-command.json').write_text(json.dumps({'argv':new,'LD_LIBRARY_PATH':ld_path},indent=2)+'\n')
    env=os.environ.copy();env['LD_LIBRARY_PATH']=ld_path
    with (evidence/'qemu.stderr.log').open('w') as log:
        child=subprocess.Popen(new,cwd=root/'run',env=env,stdin=subprocess.DEVNULL,stdout=log,stderr=log,start_new_session=True)
    def connect():
        if child.poll() is not None:raise RuntimeError(f'restored QEMU exited {child.returncode}')
        try:return QMP(socket,evidence/'restored-qmp.jsonl')
        except (FileNotFoundError,ConnectionRefusedError):return None
    restored=wait_for(connect,15)
    restored.command('migrate-incoming',{'uri':'exec:cat '+shlex.quote(str(state))})
    def loaded():
        current=restored.command('query-status')
        return current if current['status']=='paused' and not current['running'] else None
    final=wait_for(loaded)
    os.sched_setaffinity(child.pid,emulator)
    current=restored.command('query-cpus-fast')
    for cpu in current:os.sched_setaffinity(cpu['thread-id'],affinity[str(cpu['cpu-index'])])
    verified={str(c['cpu-index']):sorted(os.sched_getaffinity(c['thread-id'])) for c in current}
    assert verified==affinity
    (evidence/'restored.json').write_text(json.dumps({'pid':child.pid,'status':final,'cpus':current,'vcpu_affinity':verified,'emulator_affinity':sorted(os.sched_getaffinity(child.pid))},indent=2)+'\n')
    restored.close()
    print('Preserved paused Linux4 VM; trace enabled; no guest resume',flush=True)


if __name__=='__main__':main()
