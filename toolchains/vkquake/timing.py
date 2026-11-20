# SPDX-License-Identifier: MIT
"""Strict parsing of the shared, post-timedemo frame interval report."""
import math
import re
import statistics


def frame_distribution(intervals):
    ordered=sorted(intervals)
    count=len(ordered)
    return dict(min=ordered[0]*1000,median=statistics.median(ordered)*1000,
                p95=ordered[math.ceil(count*.95)-1]*1000,
                p99=ordered[math.ceil(count*.99)-1]*1000,max=ordered[-1]*1000)


def parse(serial):
    headers=re.findall(r'^timedemo-timing frames=(\d+) samples=(\d+) overflow=([01]) width=(\d+) height=(\d+) vsync=([01]) msaa=(\d+) seconds=([0-9.]+)$',serial,re.M)
    if not headers:return None
    if len(headers)!=1 or serial.splitlines().count('timedemo-timing-end')!=1:
        raise ValueError('incomplete or ambiguous frame timing report')
    frames,count,overflow,width,height,vsync,msaa=map(int,headers[0][:7]);seconds=float(headers[0][7])
    rows=re.findall(r'^timedemo-frame (\d+) ([0-9.]+)$',serial,re.M)
    if overflow or not frames or frames!=count or count!=len(rows) or width<=0 or height<=0:
        raise ValueError('frame timing coverage mismatch')
    intervals=[]
    for index,(ordinal,value) in enumerate(rows):
        sample=float(value)
        if int(ordinal)!=index or not math.isfinite(sample) or sample<0:raise ValueError('invalid frame interval')
        intervals.append(sample)
    if not math.isfinite(seconds) or seconds<=0 or not math.isclose(sum(intervals),seconds,rel_tol=1e-7,abs_tol=count*1e-9):
        raise ValueError('frame intervals do not cover the measured duration')
    # Keep the first captured interval explicit. The steady reporting window
    # is precisely ordinals 1..N-1, with no additional trimming or warmup.
    steady=intervals[1:]
    return dict(first_frame_ms=intervals[0]*1000, percentile_method='nearest-rank', frames=frames,seconds=seconds,fps=frames/seconds,width=width,height=height,vsync=vsync,msaa=msaa,
                frame_ms=frame_distribution(intervals),
                steady_start_ordinal=1,steady_frames=len(steady),
                steady_frame_ms=frame_distribution(steady) if steady else None,
                steady_fps=len(steady)/sum(steady) if steady and sum(steady)>0 else None,
                intervals_seconds=intervals)


def present_mode(serial, vsync):
    # Later map changes may recreate the swapchain. Only the mode in effect
    # before the measured interval belongs to this result.
    modes=re.findall(r'Using (FIFO|MAILBOX|IMMEDIATE) present mode',
                     serial.split('timedemo-timing frames=',1)[0])
    if not modes:raise ValueError('missing actual Vulkan present mode')
    if vsync==0 and modes[-1]!='IMMEDIATE':
        raise ValueError('uncapped comparison requires actual IMMEDIATE presentation')
    return modes[-1]


def parse_gpu(serial):
    """GPU queue elapsed and CPU frame-slot fence waits, in submission order.

    Scope includes demo startup/warmup submissions; do not join these ordinals
    to timedemo-frame rows or infer shader utilization from queue elapsed.
    """
    lines=serial.splitlines()
    headers=[line for line in lines if line.startswith('timedemo-gpu samples=')]
    if not headers:return None
    match=re.fullmatch(r'timedemo-gpu samples=(\d+) overflow=([01]) failures=(\d+) valid_bits=(\d+) period_ns=([0-9.]+) scope=rendered-submissions',headers[0])
    if len(headers)!=1 or not match or lines.count('timedemo-gpu-end')!=1:
        raise ValueError('incomplete or ambiguous GPU timing report')
    count,overflow,failures,bits=map(int,match.groups()[:4]);period=float(match[5])
    if not 0<count<=65536 or overflow or failures or not 1<=bits<=64 or not math.isfinite(period) or period<=0:
        raise ValueError('GPU timing coverage or timestamp support failure')
    start=lines.index(headers[0]);end=lines.index('timedemo-gpu-end')
    rows=[line for line in lines if line.startswith('timedemo-gpu-frame ')]
    if end-start-1!=count or len(rows)!=count or lines[start+1:end]!=rows:
        raise ValueError('GPU timing coverage mismatch')
    gpu=[];fence=[];ticks=[]
    for ordinal,line in enumerate(rows):
        row=re.fullmatch(r'timedemo-gpu-frame (\d+) 1 ([0-9.]+) ([0-9.]+)(?: (\d+) (\d+))?',line)
        if not row or int(row[1])!=ordinal:
            raise ValueError('invalid GPU timing sample')
        elapsed,wait=map(float,row.groups()[1:3])
        if not all(math.isfinite(v) and v>=0 for v in (elapsed,wait)):
            raise ValueError('invalid GPU timing duration')
        if row[4] is not None:
            begin,end=map(int,row.groups()[3:])
            if max(begin,end)>=1<<64:raise ValueError('invalid GPU timestamp')
            ticks.append((begin,end))
        gpu.append(elapsed);fence.append(wait)
    report=dict(samples=count,scope='rendered-submissions',valid_bits=bits,period_ns=period,
                gpu_elapsed_ms=gpu,cpu_fence_wait_ms=fence)
    if ticks:
        if len(ticks)!=count:raise ValueError('incomplete GPU timestamp coverage')
        report['gpu_timestamp_ticks']=ticks
    waited = {}
    for line in lines:
        if not line.startswith('timedemo-fence-return '):
            continue
        match = re.fullmatch(r'timedemo-fence-return (\d+) waited=(\d+) cpu_seconds=([0-9.]+)', line)
        if not match:
            raise ValueError('invalid fence return')
        current, previous = map(int, match.groups()[:2])
        returned = float(match[3])
        if not previous < current < count or current in waited or not math.isfinite(returned):
            raise ValueError('invalid fence submission identity or time')
        waited[current] = dict(previous_submission=previous, returned_seconds=returned)
    if waited:
        report['slot_fence_returns'] = waited
    queue=parse_cpu_queue(serial, count)
    if queue is not None:report['cpu_queue']=queue
    phases=parse_cpu_phases(serial)
    if phases is not None:report['cpu_phases']=phases
    progs=parse_progs_phases(serial)
    if progs is not None:report['progs_phases']=progs
    bounds=parse_host_bounds(serial)
    if bounds is not None:report['host_bounds']=bounds
    origins=parse_gpu_hosts(serial, count)
    tasks=parse_render_tasks(serial)
    joins=parse_render_joins(serial, bounds)
    if any(x is not None for x in (origins,tasks,joins)):
        if any(x is None for x in (origins,tasks,joins)):
            raise ValueError('incomplete render correlation capture')
        report.update(gpu_host_frames=origins,render_tasks=tasks,render_joins=joins)
        if queue is not None:queue['host_frames']=origins
    return report


def gpu_timing_enabled(value):
    if value not in ('0','1'):raise ValueError('GPU timing selector must be 0 or 1')
    return value=='1'


def require_gpu(serial, required):
    report=parse_gpu(serial)
    if required and report is None:raise ValueError('missing requested GPU timing report')
    return report


def parse_cpu_queue(serial, expected):
    """Optional extension for older saved captures; API wall time excludes mutex acquisition."""
    lines=serial.splitlines()
    headers=[line for line in lines if line.startswith('timedemo-cpu-queue samples=')]
    if not headers:return None
    match=re.fullmatch(r'timedemo-cpu-queue samples=(\d+) overflow=0 scope=rendered-submissions mutex=(excluded|separate)',headers[0])
    if len(headers)!=1 or not match or int(match[1])!=expected or lines.count('timedemo-cpu-queue-end')!=1:
        raise ValueError('incomplete CPU queue timing report')
    start=lines.index(headers[0]);end=lines.index('timedemo-cpu-queue-end')
    rows=[line for line in lines if line.startswith('timedemo-cpu-queue-frame ')]
    if end-start-1!=expected or len(rows)!=expected or lines[start+1:end]!=rows:
        raise ValueError('CPU queue timing coverage mismatch')
    separate = match[2] == "separate"
    locks = {"submit_lock_ms": [], "present_lock_ms": []} if separate else {}
    submit=[];present=[];called=[]
    for ordinal,line in enumerate(rows):
        row=re.fullmatch(r'timedemo-cpu-queue-frame (\d+) 1 ([01]) ([0-9.]+) ([0-9.]+)' + (r' ([0-9.]+) ([0-9.]+)' if separate else ''),line)
        if not row or int(row[1])!=ordinal:raise ValueError('invalid CPU queue timing sample')
        a,b=map(float,row.groups()[2:4])
        if separate:
            for key, value in zip(locks, row.groups()[4:]):
                wait = float(value)
                if not math.isfinite(wait) or wait < 0 or (key == "present_lock_ms" and row[2] == "0" and wait):
                    raise ValueError("invalid queue mutex duration")
                locks[key].append(wait)
        if not all(math.isfinite(v) and v>=0 for v in (a,b)) or (row[2]=='0' and b!=0):
            raise ValueError('invalid CPU queue timing duration')
        submit.append(a);present.append(b);called.append(row[2]=='1')
    return dict(submit_ms=submit,present_ms=present,present_called=called,mutex=match[2],**locks)


def parse_cpu_phases(serial):
    """Main-thread host work; draw_wait is included in screen, pre sums its subphases.

    Ordinal zero is host td_startframe+1. GPU submission ordinals are separate.
    The unmeasured outer-loop gap must not be attributed to any phase.
    """
    lines=serial.splitlines()
    headers=[x for x in lines if x.startswith('timedemo-cpu-phases count=')]
    if not headers:return None
    m=re.fullmatch(r'timedemo-cpu-phases count=(\d+) capacity=65536 scope=completed-host-iterations',headers[0])
    if len(headers)!=1 or not m or lines.count('timedemo-cpu-phases-end')!=1:
        raise ValueError('invalid CPU phase report')
    count=int(m[1]);start=lines.index(headers[0]);end=lines.index('timedemo-cpu-phases-end')
    captured=[line for line in lines[start+1:end] if line.startswith('timedemo-cpu-phase ')]
    if not 0<count<=65536 or len(captured)!=count:raise ValueError('CPU phase coverage mismatch')
    names='pre key_input cbuf net csprogs input_cmd server csqc demo screen post draw_wait'.split()
    rows=[];base=None
    for ordinal,line in enumerate(captured):
        pattern=r'timedemo-cpu-phase (\d+) host_frame=(\d+) td_startframe=(\d+)'+''.join(' '+n+r'=([0-9.]+)' for n in names)
        m=re.fullmatch(pattern,line)
        if not m or int(m[1])!=ordinal:raise ValueError('invalid CPU phase row')
        frame,td=map(int,m.groups()[1:3]);values=list(map(float,m.groups()[3:]))
        if base is None:base=td
        if td!=base or frame!=td+ordinal+1 or not all(math.isfinite(v) and v>=0 for v in values):
            raise ValueError('invalid CPU phase identity or duration')
        row=dict(zip(names,values));row['host_frame']=frame
        if abs(row['pre']-sum(row[n] for n in names[1:8]))>0.00001 or row['draw_wait']>row['screen']+0.000001:
            raise ValueError('inconsistent CPU phase nesting')
        rows.append(row)
    return dict(scope='completed-host-iterations',td_startframe=base,rows_ms=rows)


def benchmark_arguments(vsync, gpu_timing, *, intel=False):
    """Shared workload policy: timedemo bypasses frame rejection, not its sleep.

    Override the saved host_maxfps before timedemo so neither guest inherits
    an accidental delay from a user profile. The native Intel driver lacks ray
    queries, so compare both Intel guests on the raster shadow path.
    """
    if vsync not in (0,1) or not isinstance(gpu_timing,bool):
        raise ValueError('invalid benchmark arguments')
    return (['-current','-timedemo-frametimes'] + (['-timedemo-gputimes'] if gpu_timing else []) +
            ['+vid_vsync',str(vsync),'+host_maxfps','0'] +
            (['+r_rtshadows','0'] if intel else []) + ['+timedemo','demo1'])


def parse_progs_phases(serial):
    """First measured host frame only; VM preparation is inclusive remainder."""
    lines=serial.splitlines();headers=[x for x in lines if x.startswith('timedemo-progs-phases count=')]
    if not headers:return None
    m=re.fullmatch(r'timedemo-progs-phases count=([0-3]) capacity=3 frame_slot=0 units=ms',headers[0])
    if len(headers)!=1 or not m or lines.count('timedemo-progs-phases-end')!=1:raise ValueError('invalid progs phase report')
    start=lines.index(headers[0]);end=lines.index('timedemo-progs-phases-end');count=int(m[1]);rows=[]
    if end-start-1!=count:raise ValueError('progs phase coverage mismatch')
    for i,line in enumerate(lines[start+1:end]):
        m=re.fullmatch(r'timedemo-progs-phase attempt=(\d+) filename=([A-Za-z0-9_./-]+) bytes=(\d+) success=([01]) complete=1 total_ms=([0-9.]+) file_ms=([0-9.]+) checksum_ms=([0-9.]+) vmprep_ms=([0-9.]+)(?: file_complete=1 open_ms=([0-9.]+) alloc_ms=([0-9.]+) read_ms=([0-9.]+) close_ms=([0-9.]+))?',line)
        if not m or int(m[1])!=i:raise ValueError('invalid or incomplete progs phase')
        values=list(map(float,m.groups()[4:8]))
        if not all(math.isfinite(v) and v>=0 for v in values) or abs(values[0]-sum(values[1:]))>0.000002:
            raise ValueError('inconsistent progs phase duration')
        rows.append(dict(filename=m[2],bytes=int(m[3]),success=m[4]=='1',**dict(zip(('total_ms','file_ms','checksum_ms','vmprep_ms'),values))))
        if m[9] is not None:
            stages=list(map(float,m.groups()[8:12]))
            if not all(math.isfinite(v) and v>=0 for v in stages) or sum(stages)>values[1]+0.000003:
                raise ValueError('inconsistent COM_LoadFile phase duration')
            rows[-1]['load_file_ms']=dict(zip(('open','alloc','read','close'),stages))
    return rows


def parse_host_bounds(serial):
    """Absolute process-clock boundaries; never join GPU ordinals by position."""
    lines=serial.splitlines()
    headers=[x for x in lines if x.startswith('timedemo-host-bounds count=')]
    if not headers:return None
    m=re.fullmatch(r'timedemo-host-bounds count=(\d+) clock=Sys_DoubleTime units=seconds',headers[0])
    if len(headers)!=1 or not m or lines.count('timedemo-host-bounds-end')!=1:
        raise ValueError('invalid host boundary report')
    count=int(m[1]);start=lines.index(headers[0]);end=lines.index('timedemo-host-bounds-end')
    if not 0<count<=65536 or end-start-1!=count:raise ValueError('host boundary coverage mismatch')
    rows=[]
    for i,line in enumerate(lines[start+1:end]):
        m=re.fullmatch(r'timedemo-host-bound (\d+) host_frame=(\d+) begin=([0-9.]+) end=([0-9.]+)',line)
        if not m or int(m[1])!=i:raise ValueError('invalid host boundary row')
        begin,finish=map(float,m.groups()[2:])
        if not all(math.isfinite(x) for x in (begin,finish)) or finish<begin:
            raise ValueError('invalid host boundary clock')
        if rows and (int(m[2])!=rows[-1]['host_frame']+1 or begin<rows[-1]['end_seconds']):
            raise ValueError('nonmonotonic host boundaries')
        rows.append(dict(host_frame=int(m[2]),begin_seconds=begin,end_seconds=finish,
                         outer_gap_ms=None if not rows else (begin-rows[-1]['end_seconds'])*1000))
    return rows


def _correlation_block(serial, name, header_pattern, limit):
    lines=serial.splitlines();prefix='timedemo-'+name
    headers=[x for x in lines if x.startswith(prefix+' ')]
    terminator=prefix+'-end'
    row_prefix={'gpu-hosts':'timedemo-gpu-host ', 'render-tasks':'timedemo-render-task ', 'render-joins':'timedemo-render-join '}[name]
    related=any(x.startswith(prefix) or x.startswith(row_prefix) for x in lines)
    if not headers:
        if related:raise ValueError('orphan '+name+' rows')
        return None
    m=re.fullmatch(header_pattern,headers[0])
    if len(headers)!=1 or not m or lines.count(terminator)!=1:
        raise ValueError('invalid '+name+' report')
    count=int(m[1]);a=lines.index(headers[0]);b=lines.index(terminator)
    if not 0<=count<=limit or b-a-1!=count or sum(x.startswith(row_prefix) for x in lines)!=count:
        raise ValueError(name+' coverage mismatch')
    return lines[a+1:b]


def parse_gpu_hosts(serial, expected):
    """Explicit origin identity, including warmup/finish submissions without host rows."""
    rows=_correlation_block(serial,'gpu-hosts',r'timedemo-gpu-hosts samples=(\d+)',65536)
    if rows is None:return None
    if len(rows)!=expected:raise ValueError('GPU host coverage mismatch')
    frames=[]
    for i,line in enumerate(rows):
        m=re.fullmatch(r'timedemo-gpu-host (\d+) host_frame=(\d+)',line)
        if not m or int(m[1])!=i:raise ValueError('invalid GPU host identity')
        frame=int(m[2])
        if frames and frame<frames[-1]:raise ValueError('nonmonotonic GPU origins')
        frames.append(frame)
    return frames


def parse_render_tasks(serial):
    """Queue-to-start includes worker availability and OS wake/scheduling, not runnable state."""
    rows=_correlation_block(serial,'render-tasks',
        r'timedemo-render-tasks count=(\d+) overflow=0 clock=Sys_DoubleTime units=seconds',65536*5)
    if rows is None:return None
    result=[];seen=set()
    for i,line in enumerate(rows):
        m=re.fullmatch(r'timedemo-render-task (\d+) host_frame=(\d+) task=(begin|setup|draw_done|gui|end) worker=(\d+)'+
                       ''.join(' '+n+r'=([0-9.]+)' for n in ('assigned','ready','enqueued','start','finish')),line)
        if not m or int(m[1])!=i:raise ValueError('invalid render task identity')
        frame=int(m[2]);name=m[3];worker=int(m[4]);v=list(map(float,m.groups()[4:]))
        if (frame,name) in seen or not all(math.isfinite(x) and x>0 for x in v) or v!=sorted(v):
            raise ValueError('invalid render task lifecycle')
        seen.add((frame,name))
        row=dict(host_frame=frame,task=name,worker=worker)
        row.update(zip(('assigned_seconds','ready_seconds','enqueued_seconds','start_seconds','finish_seconds'),v))
        row.update(dependency_ms=(v[1]-v[0])*1000,enqueue_ms=(v[2]-v[1])*1000,
                   queue_to_start_ms=(v[3]-v[2])*1000,body_ms=(v[4]-v[3])*1000)
        result.append(row)
    return result


def parse_render_joins(serial, bounds=None):
    rows=_correlation_block(serial,'render-joins',
        r'timedemo-render-joins count=(\d+) clock=Sys_DoubleTime units=seconds',65536)
    if rows is None:return None
    result=[]
    for i,line in enumerate(rows):
        m=re.fullmatch(r'timedemo-render-join (\d+) host_frame=(\d+) begin=([0-9.]+) end=([0-9.]+)',line)
        if not m or int(m[1])!=i:raise ValueError('invalid render join identity')
        frame=int(m[2]);a,b=map(float,m.groups()[2:])
        if not all(math.isfinite(x) for x in (a,b)) or b<a or (a==0)!=(b==0):
            raise ValueError('invalid render join lifecycle')
        if result and frame!=result[-1]['host_frame']+1:raise ValueError('render join host coverage')
        if bounds is not None:
            if len(bounds)!=len(rows) or frame!=bounds[i]['host_frame'] or (a and
                (a<bounds[i]['begin_seconds'] or b>bounds[i]['end_seconds'])):
                raise ValueError('render join outside originating host')
        result.append(dict(host_frame=frame,begin_seconds=a,end_seconds=b,wait_ms=(b-a)*1000))
    return result
