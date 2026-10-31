"""Bind /proc cost to one complete unchanged 400-event workload.

No samples/captures are fabricated. Outer and inner tick brackets retain the
sampling uncertainty; acceptance compares candidate upper to control lower.
"""
from pathlib import Path
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
# Executed from ignored target/cpu-cost-stage during the frozen qualification.
sys.path.insert(0, str(ROOT/'tests/desktop-media'))
from idle_oracle import parse_stat, cpu_delta


def snapshot(pid, tid):
    real_start = time.time_ns()
    mono_start = time.monotonic_ns()
    process = Path(f'/proc/{pid}/stat').read_text()
    vcpu = Path(f'/proc/{pid}/task/{tid}/stat').read_text()
    mono_end = time.monotonic_ns()
    real_end = time.time_ns()
    return dict(real_start_ns=real_start, real_end_ns=real_end,
                monotonic_ns=(mono_start+mono_end)//2,
                read_span_ns=mono_end-mono_start,
                raw_process_stat=process, raw_vcpu_stat=vcpu,
                process=parse_stat(process), vcpu=parse_stat(vcpu))


def identity(observation, packets):
    pid, tid = observation.get('qemu_pid'), observation.get('vcpu_tid')
    if any(type(n) is not int or not 0<n<=2**31-1 for n in (pid,tid)):
        raise ValueError('invalid actual process/thread identity')
    queries=[p['host-command'] for p in packets if p.get('host-command',{}).get('execute')=='query-cpus-fast']
    if len(queries)!=1 or queries[0].get('id')!='observe-cpus':
        raise ValueError('one owned observer query required')
    replies=[p for p in packets if p.get('id')=='observe-cpus']
    if len(replies)!=1 or replies[0]!=observation.get('qmp'):
        raise ValueError('raw owned reply mismatch')
    cpus=replies[0].get('return')
    if not isinstance(cpus,list) or len(cpus)!=1 or not isinstance(cpus[0],dict) or type(cpus[0].get('cpu-index')) is not int or cpus[0]['cpu-index']!=0 or cpus[0].get('thread-id')!=tid:
        raise ValueError('actual unique vCPU0 mismatch')
    if any(p.get('event')=='STOP' or p.get('host-command',{}).get('execute') in ('stop','human-monitor-command') for p in packets):
        raise ValueError('measurement interrupted')
    return pid,tid


def reduce(samples, reports, observation, packets, ticks):
    pid,tid=identity(observation,packets)
    if len(reports)!=400 or any(not r.get('accepted') for r in reports):
        raise ValueError('complete accepted 400-event workload required')
    if [r.get('kind') for r in reports]!=['key']*200+['wheel']*200:
        raise ValueError('unchanged ordered workload required')
    start,end=reports[0]['input_host_us']*1000,reports[-1]['flush_host_us']*1000
    if end<=start:raise ValueError('invalid workload interval')
    for i,s in enumerate(samples):
        if s['real_end_ns']<s['real_start_ns'] or s['read_span_ns']>5_000_000:
            raise ValueError('unbounded read/clock regression')
        for kind,want in [('process',pid),('vcpu',tid)]:
            parsed=parse_stat(s['raw_'+kind+'_stat'])
            if parsed!=s[kind] or parsed['pid']!=want:raise ValueError('raw proc identity mismatch')
        if i and (s['real_start_ns']<=samples[i-1]['real_end_ns'] or s['monotonic_ns']<=samples[i-1]['monotonic_ns']):
            raise ValueError('realtime samples overlap/regress')
    before=[s for s in samples if s['real_end_ns']<=start]
    after=[s for s in samples if s['real_start_ns']>=end]
    inner=[s for s in samples if s['real_start_ns']>=start and s['real_end_ns']<=end]
    if not before or not after or len(inner)<2:raise ValueError('missing endpoint brackets')
    a,b=before[-1],after[0]
    # Setup/normal teardown is retained but not part of this workload. In
    # particular, a later zombie cannot invalidate an earlier live bracket.
    cpu_delta([s for s in samples if a['monotonic_ns']<=s['monotonic_ns']<=b['monotonic_ns']],ticks)
    slack=[start-a['real_start_ns'],b['real_end_ns']-end]
    if max(slack)>25_000_000:raise ValueError('endpoint uncertainty exceeds25ms')
    wall=(end-start)/1e9
    outer=cpu_delta([a,b],ticks);inside=cpu_delta([inner[0],inner[-1]],ticks)
    # Realtime QEMU trace and /proc monotonic span must agree to the declared
    # 2ms+100ppm tolerance. Carry that whole tolerance into conservative bounds.
    uncertainty=0.002+outer['wall_seconds']*0.0001
    real_outer=(b['real_end_ns']-a['real_start_ns'])/1e9
    if abs(real_outer-outer['wall_seconds'])>uncertainty or wall<=uncertainty:
        raise ValueError('trace/proc clock disagreement')
    costs={}
    for kind in ('process','vcpu'):
        costs[kind]={'mean_outer_percent':outer[kind+'_cpu_percent'],
                     'lower_percent':max(0,inside[kind+'_cpu_seconds']-2/ticks)/(wall+uncertainty)*100,
                     'upper_percent':(outer[kind+'_cpu_seconds']+2/ticks)/(wall-uncertainty)*100}
    return dict(accepted=400,rejected=0,input_start_host_ns=start,flush_end_host_ns=end,
                workload_seconds=wall,endpoint_outer_slack_ns=slack,
                clock_uncertainty_seconds=uncertainty,tick_quantum_seconds=2/ticks,costs=costs,
                outer_samples=[a,b],inner_samples=[inner[0],inner[-1]])


def compare(first,candidate,last):
    result={kind:{'candidate_upper':candidate['costs'][kind]['upper_percent'],
                  'limit':max(c['costs'][kind]['lower_percent'] for c in (first,last))+10}
            for kind in ('process','vcpu')}
    for r in result.values():r['passed']=r['candidate_upper']<=r['limit']
    return dict(costs=result,passed=all(r['passed'] for r in result.values()),
                rule='candidate upper bound <= max(two deadline control lower bounds)+10 percentage points')
