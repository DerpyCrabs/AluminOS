#!/usr/bin/env python3
"""Validate retained QEMU backing identities/settings, not equal OS working sets."""
import argparse, json, pathlib, platform, re
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('roots',type=pathlib.Path,nargs='+')
p.add_argument('--output',type=pathlib.Path,required=True)
a=p.parse_args()
assert platform.node() in ('spark-acb5','spark-a862','spark-13c3')
rows=[];settings=None;identities=set()
def fields(text):
    return {key:int(value) for key,value in re.findall(r'^([A-Za-z_]+):\s+(\d+) kB$',text,re.M)}
for root in a.roots:
    for file in sorted(root.glob('*-speedometer-*/measurement.json')):
        d=file.parent;m=json.loads(file.read_text())
        before=json.loads((d/'backing-before.json').read_text());after=json.loads((d/'backing-after.json').read_text())
        identity=(before['pid'],before['starttime'])
        assert identity not in identities;identities.add(identity)
        assert identity==(after['pid'],after['starttime'])
        assert before['host']==after['host']=='spark-acb5'
        assert before['command']==after['command']
        command=before['command']
        def option(name):return command[command.index(name)+1]
        assert option('-m')=='8192M' and option('-accel')=='kvm' and option('-cpu')=='host'
        assert option('-machine')=='virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off'
        assert option('-smp')==('1' if m['configuration']=='native1' else '4')
        assert before['thp']==after['thp']
        if settings is None:settings=before['thp']
        assert before['thp']==settings, 'host THP policy changed across trials'
        begin=m['profile_start_ns'] if m['configuration'].startswith('native') else m['navigation_action_ns']
        end=m['profile_end_ns'] if m['configuration'].startswith('native') else m['final_frame_capture_ns']
        assert before['finish_monotonic_ns']<=begin<=end<=after['begin_monotonic_ns']
        for state in (before,after): assert fields(state['status']).get('VmSwap')==0, 'nonzero QEMU swap in retained snapshot'
        rows.append(dict(configuration=m['configuration'],trial=m['trial'],identity=identity,
            before_kib=fields(before['smaps_rollup']),after_kib=fields(after['smaps_rollup']),
            host_memtotal_kib=fields(before['host_meminfo'])['MemTotal']))
assert rows and len({r['host_memtotal_kib'] for r in rows})==1
a.output.write_text(json.dumps(dict(status='pass',page_scope='speedometer',thp=settings,rows=rows,
    limitation='Whole QEMU process RSS/anonymous/hugepage accounting, not a proof of equal guest working sets or host cache residency. Fresh boots checked separately.'),indent=2)+'\n')
print(f'PASS: {len(rows)} backing identities, timed-window brackets, common VM/THP settings and zero QEMU swap in retained snapshots')
