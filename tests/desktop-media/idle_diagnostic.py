"""Replay opt-in native scalar snapshots; wait results never imply parking."""
import hashlib,json,sys
from pathlib import Path
sys.dont_write_bytecode=True
import idle_oracle

COUNTERS='Poll PollNs Immediate Native Timer CancelSelected Retired CallbackNs TimerLateNs PublishImmediate PublishTimer PublishNative PublishCancel PublishQuit PublishSource Empty RequestedExpired Requested1ms Requested5ms Requested10ms RequestedLong RequestedNone InputReady WaitEnter WaitReturn WaitNs Changed Woken TimedOut ActualExpired Actual1ms Actual5ms Actual10ms ActualLong ActualNone Notify Awoken SchedulerBudget SchedulerIdle SchedulerExpired Scheduler1ms Scheduler5ms Scheduler10ms SchedulerLong SchedulerNone LegacyStallCalls LegacyStallNs'.split()
HEADER={'version','seq','ns','overflow','dropped','smp','arch-idle-available'}

def snapshots(serial):
    rows=[]
    for line in serial[:serial.rfind('\n')+1].splitlines():
        if 'native-idle ' not in line:continue
        raw=line.split('native-idle ',1)[1].split();fields={}
        for token in raw:
            if token.count('=')!=1:raise ValueError('malformed native diagnostic token')
            key,value=token.split('=')
            if key in fields:raise ValueError('duplicate native diagnostic field')
            fields[key]=value
        if set(fields)!=HEADER|set(COUNTERS):raise ValueError('unknown/missing native diagnostic field')
        if fields.pop('version')!='1' or fields.pop('overflow')!='false' or fields.pop('dropped')!='0':raise ValueError('invalid/overflowed/dropped diagnostic')
        if fields.pop('smp')!='false' or fields.pop('arch-idle-available')!='false':raise ValueError('closed nonSMP profile required; no fake architecture zeros')
        if any(not value.isdecimal() for value in fields.values()):raise ValueError('invalid scalar value')
        row={key:int(value) for key,value in fields.items()}
        if row['seq']<=0 or row['ns']<=0 or any(value>2**64-1 for value in row.values()):raise ValueError('scalar outside native bounds')
        if rows:
            previous=rows[-1]
            if row['seq']!=previous['seq']+1 or row['ns']-previous['ns']<1_000_000_000:raise ValueError('missing/out-of-order/over-rate snapshots')
            if any(row[name]<previous[name] for name in COUNTERS):raise ValueError('counter regression')
        if row['WaitReturn']!=sum(row[name] for name in ('Changed','Woken','TimedOut')):raise ValueError('wait result accounting differs')
        if not row['WaitReturn']<=row['WaitEnter']<=row['WaitReturn']+1:raise ValueError('owner wait entry/return mismatch')
        if row['Empty']!=row['WaitEnter']+row['InputReady']:raise ValueError('empty queue did not enter wait or return ready')
        for prefix,total in [('Requested','Empty'),('Actual','WaitEnter'),('Scheduler','SchedulerIdle')]:
            if sum(row[prefix+suffix] for suffix in ('Expired','1ms','5ms','10ms','Long','None'))!=row[total]:raise ValueError('deadline bucket sum mismatch')
        if row['Retired']>sum(row[name] for name in ('Immediate','Native','Timer','CancelSelected')):raise ValueError('retirement without actual selection')
        if row['LegacyStallCalls']>row['SchedulerIdle']:raise ValueError('stall without idle observation')
        rows.append(row)
    return rows

def interval(before,during):
    prior=snapshots(before);all_rows=snapshots(before+during)
    if not prior or len(all_rows)-len(prior)<8:raise ValueError('insufficient actual diagnostic snapshots')
    start,end=prior[-1],all_rows[-1]
    delta={name:end[name]-start[name] for name in COUNTERS}
    seconds=(end['ns']-start['ns'])/1e9
    if not 8<=seconds<=62:raise ValueError('unbounded native snapshot interval')
    return {'native_snapshot_seconds':seconds,'first_seq':start['seq'],'last_seq':end['seq'],'deltas':delta,'arch_idle_available':False,'actual_park_count_available':False,'elapsed_is_exclusive_cpu':False}

def replay(directory):
    path=Path(directory);base=idle_oracle.replay(path)
    result=json.loads((path/'result.json').read_text());serial=(path/'serial.log').read_text(errors='replace')
    phases=[]
    for row in result['phases']:
        a,b=row['serial_start'],row['serial_end']
        phases.append(dict(label=row['label'],**interval(serial[:a],serial[a:b])))
    inputs=json.loads((path/'inputs.json').read_text());boot=Path(inputs['boot'])
    manifest_path=Path(inputs['source_manifest'])
    if manifest_path.resolve()!=(boot.parent/'source-manifest.json').resolve():raise ValueError('counter source manifest differs from boot invocation')
    manifest=json.loads(manifest_path.read_text())['files'];hashes={};current_matches=True
    root=Path(__file__).resolve().parents[2]
    for name in ['kernel/src/browser_idle_counters.rs','kernel/src/browser_idle.rs','kernel/src/browser_owner.rs','kernel/src/browser_guest.rs','services/executor/src/lib.rs','kernel/Cargo.toml','xtask/src/desktop_media.rs','xtask/src/main.rs']:
        source=manifest_path.parent/'source'/name
        if source.is_symlink() or not source.is_file():raise ValueError('missing/nonregular frozen counter source')
        digest=hashlib.sha256(source.read_bytes()).hexdigest()
        if digest!=manifest.get(name):raise ValueError('frozen counter source changed')
        hashes[name]=digest
        current_matches &= hashlib.sha256((root/name).read_bytes()).hexdigest()==digest
    if b'native-idle version=1' not in (path/'fat/kernel').read_bytes():raise ValueError('actual kernel lacks enabled counter protocol')
    return dict(base,native_diagnostic=True,phases=phases,frozen_native_source_sha256=hashes,current_native_source_matches=current_matches)

if __name__=='__main__':print(json.dumps(replay(sys.argv[1]),indent=2))
