"""Native GPU compositor observations and its immutable startup readback."""
import re
from scanout_samples import distribution

PHASES=('gpu-capture-start','gpu-encode-start','gpu-submitted','gpu-presented')
TIMES=('gpu-render-ns','gpu-scanout-copy-ns')
COPY=('gpu-cached-textures','gpu-copied-pixels')
COUNTS=('gpu-upload-bytes','gpu-textures','gpu-draws')


def summarize(events):
    grouped={}
    for row in events:
        if row['kind'] not in PHASES+COUNTS+TIMES+COPY:continue
        output=row['view']
        if not isinstance(output,int) or not 0<=output<2**32:raise ValueError('invalid GPU output identity')
        grouped.setdefault(output,[]).append(dict(row,view=0))
    if not grouped:return _summarize_one([])
    result=None
    for output,rows in sorted(grouped.items()):
        one=_summarize_one(rows)
        if result is None:result=dict(one,outputs={},frames=[],incomplete=[])
        result['outputs'][str(output)]=one['outputs']['0']
        result['frames'].extend(dict(frame,output=output) for frame in one['frames'])
        result['incomplete'].extend(dict(frame,output=output) for frame in one['incomplete'])
    return result


def _summarize_one(events):
    groups={}
    for row in events:
        if row['kind'] in PHASES+COUNTS+TIMES+COPY:
            groups.setdefault((row['view'],row['operation']),[]).append(row)
    frames=[];incomplete=[]
    for (output,frame),rows in sorted(groups.items()):
        if output!=0 or frame<=0:raise ValueError('invalid GPU frame identity')
        kinds=[r['kind'] for r in rows]
        if len(kinds)!=len(set(kinds)):raise ValueError('duplicate GPU frame observation')
        phases=[r for r in rows if r['kind'] in PHASES]
        if [r['kind'] for r in phases]!=list(PHASES) or not all(k in kinds for k in COUNTS):
            incomplete.append(dict(output=output,frame=frame,phases=kinds));continue
        ns=[r['guest_ns'] for r in phases]
        if ns!=sorted(ns):raise ValueError('GPU compositor CPU clock regressed')
        counts={r['kind']:r['detail'] for r in rows if r['kind'] in COUNTS}
        if counts['gpu-draws']<=0 or any(v<0 for v in counts.values()):raise ValueError('invalid GPU draw counters')
        if phases[-1]['detail']<=0:raise ValueError('invalid GPU presentation stamp')
        frames.append(dict(output=output,frame=frame,capture_ns=ns[1]-ns[0],encode_upload_ns=ns[2]-ns[1],
            retirement_observation_ns=ns[3]-ns[2],total_ns=ns[3]-ns[0],observed_begun_ns=ns[3],
            gpu_stamp=phases[-1]['detail'],upload_bytes=counts['gpu-upload-bytes'],textures=counts['gpu-textures'],
            draws=counts['gpu-draws'],diagnostic_readback=bool(phases[0]['detail'])))
        copy={r['kind']:r['detail'] for r in rows if r['kind'] in COPY}
        if copy:
            if (set(copy)!=set(COPY) or not 0<=copy[COPY[0]]<=counts['gpu-textures']
                    or copy[COPY[1]]<=0):
                raise ValueError('incomplete or invalid GPU copy counters')
            frames[-1].update(cached_textures=copy[COPY[0]],copied_pixels=copy[COPY[1]])
        times={r['kind']:r['detail'] for r in rows if r['kind'] in TIMES}
        if times:
            if set(times)!=set(TIMES) or any(v<0 for v in times.values()):
                raise ValueError('incomplete or invalid GPU hardware timestamps')
            frames[-1].update(gpu_render_ns=times[TIMES[0]],gpu_scanout_copy_ns=times[TIMES[1]])
    intervals=[];gpu_deltas=[];missing=0
    for a,b in zip(frames,frames[1:]):
        if b['gpu_stamp']<=a['gpu_stamp'] or b['observed_begun_ns']<a['observed_begun_ns']:
            raise ValueError('GPU presentation clock regressed')
        if b['frame']!=a['frame']+1:missing+=b['frame']-a['frame']-1;continue
        intervals.append(b['observed_begun_ns']-a['observed_begun_ns']);gpu_deltas.append(b['gpu_stamp']-a['gpu_stamp'])
    output={k:distribution([f[k] for f in frames]) for k in ('capture_ns','encode_upload_ns','retirement_observation_ns','total_ns','upload_bytes')}
    for key in ('gpu_render_ns','gpu_scanout_copy_ns','cached_textures','copied_pixels','textures','draws'):
        output[key]=distribution([f[key] for f in frames if key in f])
    output['hardware_timestamp_frames']=sum('gpu_render_ns' in f for f in frames)
    output.update(observed_interval_ns=distribution(intervals),gpu_delta_ticks=distribution(gpu_deltas),missing_frames=missing,
                  uploaded_bytes=sum(f['upload_bytes'] for f in frames),zero_upload_frames=sum(f['upload_bytes']==0 for f in frames))
    return dict(scope='GPU composition: CPU capture/encoding and observed retirement including scheduling and display wait; Hardware timestamp fields, when present, measure instrumented compositor upload/render and scanout copy commands, excluding Skia production, CPU scheduling and display wait. Not a 60 fps acceptance.',
                outputs={'0':output},frames=frames,incomplete=incomplete)


def _snapshot_fields(serial,prefix,label):
    records=[line for line in serial.splitlines() if line.startswith(prefix)]
    if len(records)!=1:raise ValueError(f'ambiguous GPU {label} snapshot')
    m=re.fullmatch(re.escape(prefix)+r'frame=([1-9][0-9]*) virtual=(0x[0-9a-f]+) width=([0-9]+) height=([0-9]+) pitch=([0-9]+) bytes=([0-9]+) hash=([0-9a-f]{16})',records[0])
    if not m:raise ValueError(f'invalid GPU {label} snapshot')
    frame=int(m[1]);address=int(m[2],16);width,height,pitch,size=map(int,m.group(3,4,5,6))
    if not (0<width<=8192 and 0<height<=8192 and pitch==width*4 and size==pitch*height
            and 0xffff800000000000<=address<2**64-size):raise ValueError(f'invalid GPU {label} snapshot extent')
    return dict(virtual=address,width=width,height=height,pitch=pitch,bytes=size,frame=frame,fnv1a64=m[7],format='BGRA8')


def snapshot_descriptor(serial,events):
    if 'AluminOS: browser-native gpu-native-capture ' in serial:
        d=_snapshot_fields(serial,'AluminOS: browser-native gpu-native-capture ','native startup')
        completed=[f for f in summarize(events)['frames'] if f['output']==0 and f['frame']==d['frame']]
        if len(completed)!=1:raise ValueError('native snapshot lacks completed GPU frame')
        if not any(e.get('kind')=='content-presented' and e.get('view')==2 for e in events):
            raise ValueError('native snapshot lacks shell GPU publication')
        d['scope']='Immutable readback of a completed GPU output after native shell publication; requires visual inspection, no CPU scene oracle comparison'
        return d
    d=_snapshot_fields(serial,'AluminOS: browser-native gpu-capture ','startup')
    proofs=[line for line in serial.splitlines() if line.startswith('AluminOS: browser-native gpu-scanout ')]
    if proofs!=[f"AluminOS: browser-native gpu-scanout shell=2 pixels={d['width']*d['height']} verified=1"]:
        raise ValueError('snapshot lacks full pixel comparison')
    completed=[f for f in summarize(events)['frames'] if f['output']==0 and f['frame']==d['frame'] and f['diagnostic_readback']]
    if len(completed)!=1:raise ValueError('snapshot lacks completed GPU frame')
    d['scope']='Immutable diagnostic readback of a completed startup GPU scanout, compared in guest against CPU scene oracle; not current screen or physical monitor capture'
    return d


def final_snapshot_descriptor(serial,events):
    prefix='AluminOS: browser-native gpu-final-capture '
    d=_snapshot_fields(serial,prefix,'final')
    lines=serial.splitlines()
    capture=next(i for i,line in enumerate(lines) if line.startswith(prefix))
    stopped=[i for i,line in enumerate(lines) if re.fullmatch(r'AluminOS: browser-native gpu-compositor stopped buffers=[0-9]+ bytes=[0-9]+ pending=0',line)]
    verified=[i for i,line in enumerate(lines) if line in ('AluminOS: browser-native gpu-stop-qualification completed owner=alive','AluminOS: browser-native system-shutdown completed')]
    if len(stopped)!=1 or len(verified)!=1 or not capture<stopped[0]<verified[0]:
        raise ValueError('final snapshot lacks completed shutdown ordering')
    summary=summarize(events)
    if summary['incomplete'] or not summary['frames'] or d['frame']!=max((f['frame'] for f in summary['frames'] if f['output']==0),default=0):
        raise ValueError('final snapshot is not the last completed GPU frame')
    d['scope']='Immutable diagnostic readback of the last completed GPU scanout before shutdown; pixel content requires inspection, not physical monitor verification'
    return d


def verify_snapshot(data,descriptor):
    if len(data)!=descriptor['bytes']:raise ValueError('short GPU snapshot')
    h=0xcbf29ce484222325
    for b in data:h=((h^b)*0x100000001b3)&0xffffffffffffffff
    if f'{h:016x}'!=descriptor['fnv1a64']:raise ValueError('GPU snapshot hash mismatch')


def capture_arguments(descriptor,filename):
    # QMP memsave accepts a signed int64; preserve the high-half x86 address
    # bits when the target debug memory reader converts it back to an address.
    return dict(val=descriptor['virtual']-(1<<64),size=descriptor['bytes'],filename=filename,**{'cpu-index':0})


def validate_outputs(serial,timing):
    """Every configured output must retire its own sequence of GPU frames."""
    outputs={}
    prefix='AluminOS: browser-native gpu-output '
    for line in serial.splitlines():
        if not line.startswith(prefix):continue
        m=re.fullmatch(re.escape(prefix)+r'index=([0-9]+) x=([0-9]+) y=([0-9]+) width=([0-9]+) height=([0-9]+)',line)
        if not m:raise ValueError('invalid GPU output geometry')
        index,x,y,width,height=map(int,m.groups())
        if index in outputs or min(width,height)<=0 or max(x+width,y+height)>2**31-1:
            raise ValueError('invalid or duplicate GPU output')
        for other in outputs.values():
            a,b,w,h=other['rectangle']
            if x<a+w and a<x+width and y<b+h and b<y+height:raise ValueError('overlapping GPU outputs')
        outputs[index]=dict(rectangle=[x,y,width,height])
    if not outputs or sorted(outputs)!=list(range(len(outputs))):raise ValueError('missing GPU output inventory')
    modes={};heads=set();displays=set()
    for line in serial.splitlines():
        if not line.startswith('AluminOS: browser-native gpu-output-mode '):continue
        m=re.fullmatch(r'AluminOS: browser-native gpu-output-mode index=([0-9]+) display=(0x[0-9a-f]+) head=([0-9]+) width=([0-9]+) height=([0-9]+) refresh-millihz=([0-9]+) pixel-clock-hz=([0-9]+) htotal=([0-9]+) vtotal=([0-9]+)',line)
        if not m:raise ValueError('invalid GPU output mode')
        index=int(m[1]);display=int(m[2],16);head,width,height,refresh,clock,htotal,vtotal=map(int,m.groups()[2:])
        if index not in outputs or index in modes or head in heads or display in displays or not 0<=head<8 or display<=0 or display&(display-1):
            raise ValueError('invalid GPU mode identity')
        if [width,height]!=outputs[index]['rectangle'][2:] or htotal<=width or vtotal<=height or clock<=0 or refresh<=0 or clock*1000//(htotal*vtotal)!=refresh:
            raise ValueError('GPU mode disagrees with output geometry or timing')
        modes[index]=dict(display=display,head=head,refresh_millihz=refresh,pixel_clock_hz=clock,htotal=htotal,vtotal=vtotal)
        heads.add(head);displays.add(display)
    if set(modes)!=set(outputs):raise ValueError('missing GPU output mode')
    if set(timing['outputs'])!={str(i) for i in outputs}:raise ValueError('GPU output did not present')
    for index,output in outputs.items():
        frames=[f for f in timing['frames'] if f['output']==index]
        if len(frames)<2:raise ValueError('GPU output lacks repeated presentation')
        output['completed_frames']=len(frames)
        output['programmed_mode']=modes[index]
    validate_frontend_outputs(serial,outputs)
    return dict(outputs=outputs,scope='Configured desktop rectangles, native frontend mode metadata, programmed raster timings and independently retired GPU frames; not physical monitor or measured refresh-rate verification')

def validate_frontend_outputs(serial,outputs):
    observed={}
    prefix='AluminOS: shell-display '
    for line in serial.splitlines():
        if not line.startswith(prefix):continue
        match=re.fullmatch(re.escape(prefix)+r'index=([0-9]+) id=([0-9]+) x=(-?[0-9]+) y=(-?[0-9]+) width=([0-9]+) height=([0-9]+) refresh-millihz=([0-9]+)',line)
        if not match:raise ValueError('invalid frontend display metadata')
        index,identity,x,y,width,height,rate=map(int,match.groups())
        if index in observed or index not in outputs:raise ValueError('duplicate or unknown frontend output')
        expected=outputs[index];mode=expected['programmed_mode']
        if [x,y,width,height]!=expected['rectangle'] or identity!=(mode['display']<<32)|mode['head'] or rate!=mode['refresh_millihz']:
            raise ValueError('frontend display metadata disagrees with programmed mode')
        observed[index]=identity
    if set(observed)!=set(outputs):raise ValueError('missing frontend display metadata')
