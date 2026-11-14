#!/usr/bin/env python3
"""Admit CPU placement and scheduling only for an authenticated owned QEMU."""
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import re
import sys
import time


def apply(pid, request, record, original_record=None):
    record = Path(record)
    if record.exists():
        raise ValueError('affinity evidence already exists')
    proc = Path('/proc') / str(pid)
    status = dict(line.split(':', 1) for line in (proc / 'status').read_text().splitlines())
    if int(status['PPid']) != request['parent_pid']:
        raise ValueError('QEMU is not the requesting runner child')
    exe = (proc / 'exe').resolve()
    expected=request.get('executable','qemu-system-aarch64')
    if expected not in ('qemu-system-aarch64','qemu-system-x86_64') or exe.name != expected:
        raise ValueError('unexpected QEMU executable')
    start = (proc / 'stat').read_text().split(') ', 1)[1].split()[19]
    cpus, io = request['cpus'], request['io']
    if len(cpus) not in (1, 4) or len(set(cpus)) != len(cpus) or io in cpus:
        raise ValueError('invalid exclusive vCPU/emulator placement')
    if any(type(cpu) is not int or cpu < 0 for cpu in cpus + [io]):
        raise ValueError('invalid CPU index')
    rows = request['qmp']['return']
    if len(rows) != len(cpus) or sorted(row['cpu-index'] for row in rows) != list(range(len(cpus))):
        raise ValueError('actual QMP vCPU count/index mismatch')
    tids = {row['thread-id']: cpus[row['cpu-index']] for row in rows}
    if len(tids) != len(cpus) or pid in tids:
        raise ValueError('invalid QMP vCPU thread identities')
    before = {int(t.name): sorted(os.sched_getaffinity(int(t.name))) for t in (proc / 'task').iterdir()}
    if not tids.keys() <= before.keys():
        raise ValueError('QMP thread is outside owned QEMU')
    allowed=before[pid]
    if original_record is not None:
        prior=json.loads(Path(original_record).read_text())
        if (prior['status']!='applied' or prior['pid']!=pid or prior['starttime']!=start
            or prior['exe']!=str(exe) or prior['requested']['parent_pid']!=request['parent_pid']
            or prior['requested']['cpus']!=cpus or prior['requested']['io']!=io):
            raise ValueError('prior placement does not identify this owned QEMU')
        allowed=prior['before'][str(pid)]
    if not set(cpus + [io]) <= set(allowed):
        raise ValueError('selected CPUs outside original runner affinity')
    topology = {}
    for cpu in cpus + [io]:
        root = Path('/sys/devices/system/cpu') / f'cpu{cpu}'
        topology[str(cpu)] = {name: (root / name).read_text().strip() for name in (
            'topology/thread_siblings_list', 'topology/core_id', 'topology/physical_package_id',
            'regs/identification/midr_el1', 'cpufreq/cpuinfo_max_freq', 'cpufreq/scaling_governor') if (root / name).is_file()}
    siblings = [topology[str(cpu)]['topology/thread_siblings_list'] for cpu in cpus+[io]]
    if len(set(siblings)) != len(cpus)+1:
        raise ValueError('vCPUs and emulator must use distinct physical cores')
    command = (proc / 'cmdline').read_bytes()
    with exe.open('rb') as stream: exe_hash=hashlib.file_digest(stream,'sha256').hexdigest()
    result = dict(schema=1, host=socket.gethostname(), pid=pid, starttime=start,
                  time_ns=time.time_ns(), exe=str(exe), exe_sha256=exe_hash,
                  command_sha256=hashlib.sha256(command).hexdigest(), requested=request, before=before,
                  topology=topology, status='pending', phase='before-cont',
                  original_record=str(original_record) if original_record is not None else None)
    record.write_text(json.dumps(result, indent=2) + '\n')
    try:
        # Main first: future emulator helpers inherit the dedicated I/O CPU.
        for tid in [pid] + sorted(t for t in before if t != pid):
            os.sched_setaffinity(tid, [tids.get(tid, io)])
        after = {int(t.name): sorted(os.sched_getaffinity(int(t.name))) for t in (proc / 'task').iterdir()}
        if not tids.keys() <= after.keys() or any(mask != [tids.get(tid, io)] for tid, mask in after.items()):
            raise ValueError('affinity did not match actual QEMU threads')
        if (proc / 'stat').read_text().split(') ', 1)[1].split()[19] != start:
            raise ValueError('QEMU identity changed')
        result.update(status='applied', after=after)
    except Exception as error:
        result.update(status='failed', error=repr(error))
        for tid, mask in before.items():
            try:
                os.sched_setaffinity(tid, mask)
            except ProcessLookupError:
                pass
        raise
    finally:
        record.write_text(json.dumps(result, indent=2) + '\n')


def verify(pid,record):
    record=Path(record);result=json.loads(record.read_text());proc=Path('/proc')/str(pid)
    if result['status']!='applied' or result['pid']!=pid:
        raise ValueError('no applied placement for owned QEMU')
    request=result['requested'];cpus=request['cpus'];io=request['io']
    tids={r['thread-id']:cpus[r['cpu-index']] for r in request['qmp']['return']}
    final={'time_ns':time.time_ns(),'status':'failed'}
    try:
        if (proc/'stat').read_text().split(') ',1)[1].split()[19]!=result['starttime']:
            raise ValueError('QEMU identity changed')
        masks={int(t.name):sorted(os.sched_getaffinity(int(t.name))) for t in (proc/'task').iterdir()}
        final['masks']=masks
        if not tids.keys()<=masks.keys() or any(mask!=[tids.get(tid,io)] for tid,mask in masks.items()):
            raise ValueError('QEMU placement changed during run')
        final['status']='verified'
    except Exception as error:
        final['error']=repr(error);raise
    finally:
        result['final']=final;record.write_text(json.dumps(result,indent=2)+'\n')




def _scheduler_identity(pid):
    proc = Path('/proc') / str(pid)
    status = dict(line.split(':', 1) for line in (proc / 'status').read_text().splitlines())
    return dict(parent_pid=int(status['PPid']), executable=str((proc / 'exe').resolve()),
                starttime=(proc / 'stat').read_text().split(') ', 1)[1].split()[19])


def _io_priority(tid):
    value = subprocess.check_output(['ionice', '-p', str(tid)],
                                    env={**os.environ, 'LC_ALL': 'C'}, text=True).strip()
    if value == 'idle':
        return [3, 0]
    match = re.fullmatch(r'(none|best-effort|realtime): prio ([0-7])', value)
    if not match:
        raise ValueError('unrecognized ionice result: ' + value)
    return [{'none': 0, 'realtime': 1, 'best-effort': 2}[match[1]], int(match[2])]


def _set_io_priority(tid, policy):
    cls, level = policy
    command = ['ionice', '-c', str(cls)]
    if cls in (1, 2):
        command += ['-n', str(level)]
    subprocess.run(command + ['-p', str(tid)], check=True)


def _scheduler_threads(pid):
    proc = Path('/proc') / str(pid)
    return {int(t.name): dict(policy=os.sched_getscheduler(int(t.name)),
                              priority=os.sched_getparam(int(t.name)).sched_priority,
                              nice=os.getpriority(os.PRIO_PROCESS, int(t.name)),
                              io_priority=_io_priority(int(t.name)))
            for t in (proc / 'task').iterdir()}


def normalize_scheduler(pid, parent_pid, executable, record):
    """Remove inherited CPU/I/O idle policy from the owned VM threads.

    Retain main-thread nice and I/O policy; an idle main uses best-effort 4.

    Caller must hold QEMU stopped via QMP and terminate it on admission failure.
    No unrelated process or persistent host policy is modified.
    """
    record = Path(record)
    if record.exists():
        raise ValueError('scheduler evidence already exists')
    expected = str(Path(executable).resolve())
    identity = _scheduler_identity(pid)
    if identity['parent_pid'] != parent_pid or identity['executable'] != expected:
        raise ValueError('QEMU scheduler identity is not the requesting runner child')
    before = _scheduler_threads(pid)
    if pid not in before:
        raise ValueError('QEMU main thread is absent')
    result = dict(schema=1, pid=pid, identity=identity, time_ns=time.time_ns(),
                  before=before, nice=before[pid]['nice'],
                  io_priority=([2, 4] if before[pid]['io_priority'][0] == 3
                               else before[pid]['io_priority']), status='pending', phase='before-cont')
    record.write_text(json.dumps(result, indent=2) + '\n')
    try:
        # Main first so any helpers created after this point inherit normal policy.
        for tid in [pid] + sorted(t for t in before if t != pid):
            os.sched_setscheduler(tid, os.SCHED_OTHER, os.sched_param(0))
            os.setpriority(os.PRIO_PROCESS, tid, result['nice'])
            _set_io_priority(tid, result['io_priority'])
        after = _scheduler_threads(pid)
        if _scheduler_identity(pid) != identity or not before.keys() <= after.keys():
            raise ValueError('QEMU scheduler identity or thread set changed')
        if any(row != dict(policy=os.SCHED_OTHER, priority=0, nice=result['nice'],
                        io_priority=result['io_priority'])
               for row in after.values()):
            raise ValueError('QEMU scheduler normalization failed')
        result.update(status='applied', after=after)
    except Exception as error:
        result.update(status='failed', error=repr(error))
        raise
    finally:
        record.write_text(json.dumps(result, indent=2) + '\n')


def verify_scheduler(pid, record):
    """After measurement, check identity and every current or new helper TID."""
    record = Path(record)
    result = json.loads(record.read_text())
    if result['status'] != 'applied' or result['pid'] != pid:
        raise ValueError('no applied scheduler evidence for owned QEMU')
    final = dict(time_ns=time.time_ns(), status='failed')
    try:
        if _scheduler_identity(pid) != result['identity']:
            raise ValueError('QEMU scheduler identity changed')
        rows = _scheduler_threads(pid)
        final['threads'] = rows
        if pid not in rows or any(
            row != dict(policy=os.SCHED_OTHER, priority=0, nice=result['nice'],
                        io_priority=result['io_priority'])
            for row in rows.values()
        ):
            raise ValueError('QEMU scheduler policy changed during run')
        final['status'] = 'verified'
    except Exception as error:
        final['error'] = repr(error)
        raise
    finally:
        result['final'] = final
        record.write_text(json.dumps(result, indent=2) + '\n')


if __name__ == '__main__':
    apply(int(sys.argv[1]), json.loads(Path(sys.argv[2]).read_text()), sys.argv[3])
