#!/usr/bin/env python3
"""Pin only an owned, stopped QEMU from authenticated QMP thread identities."""
import hashlib
import json
import os
from pathlib import Path
import socket
import sys
import time


def apply(pid, request, record):
    record = Path(record)
    if record.exists():
        raise ValueError('affinity evidence already exists')
    proc = Path('/proc') / str(pid)
    status = dict(line.split(':', 1) for line in (proc / 'status').read_text().splitlines())
    if int(status['PPid']) != request['parent_pid']:
        raise ValueError('QEMU is not the requesting runner child')
    exe = (proc / 'exe').resolve()
    if exe.name != 'qemu-system-aarch64':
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
    if not set(cpus + [io]) <= set(before[pid]):
        raise ValueError('selected CPUs outside original runner affinity')
    topology = {}
    for cpu in cpus + [io]:
        root = Path('/sys/devices/system/cpu') / f'cpu{cpu}'
        topology[str(cpu)] = {name: (root / name).read_text().strip() for name in (
            'topology/thread_siblings_list', 'topology/core_id', 'topology/physical_package_id',
            'regs/identification/midr_el1', 'cpufreq/cpuinfo_max_freq', 'cpufreq/scaling_governor') if (root / name).is_file()}
    siblings = [topology[str(cpu)]['topology/thread_siblings_list'] for cpu in cpus]
    if len(set(siblings)) != len(cpus):
        raise ValueError('vCPUs must use distinct physical cores')
    command = (proc / 'cmdline').read_bytes()
    result = dict(schema=1, host=socket.gethostname(), pid=pid, starttime=start,
                  time_ns=time.time_ns(), exe=str(exe), exe_sha256=hashlib.file_digest(exe.open('rb'), 'sha256').hexdigest(),
                  command_sha256=hashlib.sha256(command).hexdigest(), requested=request, before=before,
                  topology=topology, status='pending', phase='before-cont')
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


if __name__ == '__main__':
    apply(int(sys.argv[1]), json.loads(Path(sys.argv[2]).read_text()), sys.argv[3])
