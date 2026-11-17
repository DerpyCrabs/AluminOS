"""Skia recording and observed producer readiness; distinct from GPU execution time."""
from bisect import bisect_right
from scanout_samples import distribution
KINDS=('gpu-paint-begin','gpu-paint-submitted','gpu-paint-ready','gpu-paint-cancelled')

def task_intervals(events):
    active={};spans={}
    for e in events:
        if e['kind']!='task-running':continue
        task=e['operation'];ns=e['guest_ns']
        if e['detail']==1:
            if task in active:raise ValueError('duplicate task resume')
            active[task]=ns
        elif e['detail']==0:
            if task not in active:continue # trace may start inside a task
            start=active.pop(task)
            if ns<start:raise ValueError('task clock regressed')
            spans.setdefault(task,[]).append((start,ns))
        else:raise ValueError('invalid task state')
    end=max((e['guest_ns'] for e in events),default=0)
    for task,start in active.items():spans.setdefault(task,[]).append((start,end))
    result={}
    for task,rows in spans.items():
        starts=[];ends=[];prefix=[0]
        for start,end in rows:
            if ends and start<ends[-1]:raise ValueError('task intervals overlap')
            starts.append(start);ends.append(end);prefix.append(prefix[-1]+end-start)
        result[task]=(starts,ends,prefix)
    return result

def elapsed(intervals,task,start,end):
    if task not in intervals:raise ValueError('recording task has no scheduler observations')
    starts,ends,prefix=intervals[task]
    def until(t):
        i=bisect_right(starts,t)-1
        return 0 if i<0 else prefix[i]+max(0,min(t,ends[i])-starts[i])
    return until(end)-until(start)

def summarize(events):
    if any(b['sequence']!=a['sequence']+1 for a,b in zip(events,events[1:])):
        raise ValueError('painting trace is incomplete or order regressed')
    groups={}
    for e in events:
        if e['kind'] not in KINDS:continue
        if e['view']<=0 or e['operation']<=0:raise ValueError('invalid painting identity')
        groups.setdefault((e['view'],e['operation']),[]).append(e)
    intervals=task_intervals(events);frames=[];incomplete=[];cancelled=[]
    for (view,frame),rows in groups.items():
        kinds=[r['kind'] for r in rows]
        if len(kinds)!=len(set(kinds)):raise ValueError('duplicate painting phase')
        if len(rows)<3:
            incomplete.append(dict(view=view,frame=frame,phases=kinds));continue
        if kinds[:2]!=list(KINDS[:2]) or kinds[2] not in KINDS[2:] or len(rows)!=3:
            raise ValueError('invalid painting phase order')
        begin,submitted,ready=rows;start=begin['guest_ns'];end=submitted['guest_ns']
        # Producers sample clocks before appending; unrelated SMP/file events
        # can interleave in publication order. Check each paint's causal order.
        if not start<=end<=ready['guest_ns']:
            raise ValueError('painting phase clock regressed')
        if begin['detail']<=0 or submitted['detail']!=0 or ready['detail']<0:
            raise ValueError('invalid painting phase counters')
        result=dict(view=view,frame=frame,task=begin['detail'],record_wall_ns=end-start,
                    scheduled_record_ns=elapsed(intervals,begin['detail'],start,end),
                    ready_observation_ns=ready['guest_ns']-end,polls=ready['detail'])
        if kinds[2]==KINDS[3]:cancelled.append(result);continue
        if ready['detail']<1:raise ValueError('ready image lacks a readiness poll')
        frames.append(result)
    return dict(frames=frames,incomplete=incomplete,cancelled=cancelled,
                distributions={k:distribution([f[k] for f in frames]) for k in ('record_wall_ns','scheduled_record_ns','ready_observation_ns','polls')},
                scope='Skia display-list execution and submission wall time and observed scheduled task time; excludes surface acquisition and DOM/layout. Readiness includes GPU/queue execution, poll cadence and scheduling, not pure GPU hardware time. No page readback added.')
