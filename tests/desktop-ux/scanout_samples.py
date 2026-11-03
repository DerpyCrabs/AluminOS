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
            'performance_lease_ns':distribution([r['detail'] for r in events if r['kind']=='performance-lease']),
            'performance_wait_ns':distribution([r['detail'] for r in events if r['kind']=='performance-wait'])}


class SourceInFlight(ValueError):
    """The staging source belongs to a frame whose presentation has not finished."""


def source_descriptor(events):
    names=('scanout-source-address','scanout-source-extent','scanout-source-storage')
    records={name:[r for r in events if r['kind']==name] for name in names}
    if any(len(rows)!=1 for rows in records.values()):raise ValueError('ambiguous scanout source')
    a,e,s=(records[name][0] for name in names)
    if len({r['view'] for r in (a,e,s)})!=1:raise ValueError('mixed source windows')
    width,height=e['detail']>>32,e['detail']&0xffffffff
    pitch,size=s['detail']>>32,s['detail']&0xffffffff
    physical=a['detail']
    if not (0<width<=8192 and 0<height<=8192 and width*4<=pitch<=8192*4
            and pitch*height<=size<=((pitch*height+4095)&~4095) and 0<physical and physical%4096==0 and physical+size<=1<<40):
        raise ValueError('invalid scanout source extent')
    phases=[]
    for name in ('scanout-stage-start','scanout-stage-end','scanout-begun'):
        rows=[r for r in events if r['kind']==name and r['view']==a['view']]
        if not rows:raise ValueError('missing source publication')
        phases.append(rows[-1])
    if [r['guest_ns'] for r in phases[:2]]!=sorted(r['guest_ns'] for r in phases[:2]) and phases[0]['operation']==phases[1]['operation']:raise ValueError('invalid source phase chronology')
    if len({r['operation'] for r in phases})!=1:raise SourceInFlight('source was being updated at capture')
    if [r['guest_ns'] for r in phases]!=sorted(r['guest_ns'] for r in phases):raise ValueError('invalid source phase chronology')
    return dict(physical=physical,width=width,height=height,pitch=pitch,bytes=size,frame=phases[-1]['operation'],
                scope='CPU staging source of a completed presentation; not physical monitor capture')
