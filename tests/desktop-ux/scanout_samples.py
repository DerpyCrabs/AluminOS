"""CPU-path timing from scanout observations; GPU clock values stay separate."""
import math

COPY_PHASES=('copy-queue-ns','copy-fence-ns','copy-drain-ns','copy-verify-ns')
PHASES=('scanout-stage-start','scanout-stage-end','scanout-copy-end','scanout-submitted','scanout-begun')


def distribution(values):
    ordered=sorted(values)
    if not ordered: return None
    return {'count':len(ordered),'p50':ordered[math.ceil(len(ordered)*.50)-1],
            'p95':ordered[math.ceil(len(ordered)*.95)-1],
            'p99':ordered[math.ceil(len(ordered)*.99)-1],'max':ordered[-1]}


def summarize(events):
    groups={};copy={}
    for row in events:
        if row['kind'] in COPY_PHASES:
            key=(row['view'],row['operation']);values=copy.setdefault(key,{})
            if row['kind'] in values: raise ValueError('duplicate copy phase')
            values[row['kind']]=row['detail']
        if row['kind'] in PHASES:
            groups.setdefault((row['view'],row['operation']),[]).append(row)
    frames=[];incomplete=[]
    for (window,frame),rows in sorted(groups.items()):
        if [r['kind'] for r in rows]!=list(PHASES):
            incomplete.append({'window':window,'frame':frame,'phases':[r['kind'] for r in rows]})
            continue
        ns=[r['guest_ns'] for r in rows]
        if ns!=sorted(ns): raise ValueError('scanout CPU clock regressed')
        frames.append({'window':window,'frame':frame,'revision':rows[0]['detail'],
                       'stage_ns':ns[1]-ns[0],'copy_ns':ns[2]-ns[1],
                       'submit_ns':ns[3]-ns[2],'wait_ns':ns[4]-ns[3],
                       'total_ns':ns[4]-ns[0],'observed_begun_ns':ns[4],
                       'gpu_stamp':rows[-1]['detail']})
        frames[-1]['copy_phases_ns']=copy.get((window,frame),{})
    outputs={}
    for window in sorted({f['window'] for f in frames}):
        selected=[f for f in frames if f['window']==window]
        intervals=[];gpu_deltas=[];missing=0
        for a,b in zip(selected,selected[1:]):
            if b['gpu_stamp']<=a['gpu_stamp']: raise ValueError('GPU presentation clock regressed')
            if b['frame']!=a['frame']+1:
                missing+=b['frame']-a['frame']-1
                continue
            intervals.append(b['observed_begun_ns']-a['observed_begun_ns'])
            gpu_deltas.append(b['gpu_stamp']-a['gpu_stamp'])
        outputs[str(window)]={key:distribution([f[key] for f in selected])
                             for key in ('stage_ns','copy_ns','submit_ns','wait_ns','total_ns')}
        outputs[str(window)]['copy_phases_ns']={kind:distribution([f['copy_phases_ns'][kind] for f in selected if kind in f['copy_phases_ns']]) for kind in COPY_PHASES}
        outputs[str(window)].update(observed_interval_ns=distribution(intervals),
                                    gpu_delta_ticks=distribution(gpu_deltas),missing_frames=missing)
    return {'scope':'Observed CPU path and raw GPU timestamps; does not establish continuous load, refresh rate or input latency.',
            'outputs':outputs,'frames':frames,'incomplete':incomplete,
            'performance_lease_ns':distribution([r['detail'] for r in events if r['kind']=='performance-lease'])}
