"""Ordinary navigation and separate rAF/publication evidence for the GPU workload."""
import time
import re
from window_progress import name_hash
from scanout_samples import distribution
from scanout_drag import point_events
URL='https://aluminos.test/browser-progress'
PULSE=name_hash('aluminos.peer.pulse')
STOPPED=name_hash('aluminos.peer.stopped')


def navigation_packets(url=URL):
    def key(name,down):return {'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}
    def chord(*names):return [key(n,True) for n in names]+[key(n,False) for n in reversed(names)]
    packets=[chord('ctrl','l')]
    for char in url:
        packets.append(chord('shift','semicolon') if char==':' else chord({'.':'dot','/':'slash','-':'minus'}.get(char,char)))
    packets.append(chord('ret'))
    return packets


def navigate(qmp,collect=lambda:None,url=URL):
    for packet in navigation_packets(url):
        qmp.call('input-send-event',{'events':packet})
        collect()
        time.sleep(.02)


def stop_packets(interaction):
    x,y,width,height=interaction['bounds']
    if width<16 or height<52:raise ValueError('browser content too small for focus')
    return [point_events(x+width//2,y+height//2,interaction['extent']),
            [{'type':'btn','data':{'button':'left','down':down}} for down in (True,False)],
            [{'type':'key','data':{'down':down,'key':{'type':'qcode','data':'f7'}}} for down in (True,False)]]


def stop(qmp,interaction,serial,collect=lambda:None):
    # Separate virtio devices do not provide a global host event order. Wait
    # for the ordinary page click to finish before sending the keyboard event.
    offset=len(serial())
    packets=stop_packets(interaction)
    for packet in packets[:-1]:
        qmp.call('input-send-event',{'events':packet})
        time.sleep(.02)
    width,height=interaction['bounds'][2:]
    pattern=(r'input-dispatch command=ViewPointer \{ window: Some\(WindowId\(NodeId\(\d+\)\)\), '
             r'configure: \d+, kind: 1, x: '+str(width//2)+r', y: '+str(height//2-36)+
             r', button: 1, buttons: 0,.*?result=Ok\(Completed\)')
    deadline=time.monotonic()+10
    while not re.search(pattern,serial()[offset:]):
        collect()
        if time.monotonic()>=deadline:raise ValueError('page focus click was not acknowledged')
        time.sleep(.02)
    qmp.call('input-send-event',{'events':packets[-1]})


def validate_stopped(events):
    marks=[r for r in events if r['kind']=='user-mark' and r['operation']==STOPPED]
    if len(marks)!=1:raise ValueError('one acknowledged animation stop required')
    if {r['view'] for r in pulses(events)}!={marks[0]['view']}:raise ValueError('animation stop belongs to a different page')
    if any(r['sequence']>marks[0]['sequence'] for r in pulses(events)):
        raise ValueError('animation continued after stop acknowledgement')
    return marks[0]['sequence']


def pulses(events):
    return [r for r in events if r['kind']=='user-mark' and r['operation']==PULSE]


def summarize(events,interaction,output_index=None):
    rows=[r for r in events if interaction['first_presentation_sequence']<=r['sequence']<=interaction['last_presentation_sequence']]
    if not rows or any(b['sequence']!=a['sequence']+1 or b['guest_ns']<a['guest_ns'] for a,b in zip(rows,rows[1:])):
        raise ValueError('incomplete animation observation')
    raf=pulses(rows)
    page_ids={r['view'] for r in raf}
    if len(page_ids)!=1:raise ValueError('ambiguous animation page identity')
    page_id=next(iter(page_ids))
    shown=[r for r in rows if r['kind'] in ('presented','content-presented') and r['view']==page_id]
    if len(raf)<2 or len(shown)<2:raise ValueError('missing real browser animation/publication')
    span=rows[-1]['guest_ns']-rows[0]['guest_ns']
    for group in [raf,shown]:
        if (group[-1]['guest_ns']-group[0]['guest_ns'])*10<span*9:
            raise ValueError('browser animation did not span the interaction')
    result=dict(page_id=page_id,raf_callbacks=len(raf),browser_publications=len(shown),
                raf_interval_ns=distribution([b['guest_ns']-a['guest_ns'] for a,b in zip(raf,raf[1:])]),
                publication_interval_ns=distribution([b['guest_ns']-a['guest_ns'] for a,b in zip(shown,shown[1:])]),
                scope='Real rAF and browser publications; publication acknowledgements may batch while affected outputs retire. GPU-ready intervals describe imported page images; selected-output intervals describe observed display retirement, not physical-monitor or sustained-FPS acceptance.')
    if output_index is not None:
        ready=[r for r in rows if r['kind']=='gpu-paint-ready' and r['view']==page_id]
        if len(ready)<2:raise ValueError('missing GPU images for the animation page')
        result['gpu_ready_frames']=len(ready)
        result['gpu_ready_interval_ns']=distribution([b['guest_ns']-a['guest_ns'] for a,b in zip(ready,ready[1:])])
        presented=[r for r in rows if r['kind']=='gpu-presented' and r['view']==output_index]
        if len(presented)<2:raise ValueError('missing presentation on selected animation output')
        result['output_index']=output_index
        result['output_presentations']=len(presented)
        result['output_observed_interval_ns']=distribution([b['guest_ns']-a['guest_ns'] for a,b in zip(presented,presented[1:])])
    return result


def target_output(serial):
    rectangles={int(i):tuple(map(int,(x,y,w,h))) for i,x,y,w,h in re.findall(
        r'^AluminOS: browser-native gpu-output index=(\d+) x=(\d+) y=(\d+) width=(\d+) height=(\d+)\r?$',serial,re.M)}
    modes=[(int(rate),int(index)) for index,rate in re.findall(
        r'^AluminOS: browser-native gpu-output-mode index=(\d+) .* refresh-millihz=(\d+) ',serial,re.M)]
    if not modes or any(i not in rectangles for _,i in modes):raise ValueError('missing output mode geometry')
    rate,index=max(modes,key=lambda item:(item[0],-item[1]))
    return dict(index=index,refresh_millihz=rate,rectangle=rectangles[index])


def focused_page(layout, serial, page_id):
    """Match the page producing rAF to its actual top-level shell window."""
    if not layout or layout['focused'] not in layout['windows']:
        return False
    parents = {int(window) for view, window in re.findall(
        r'^AluminOS: current-browser display-child view=(\d+) parent=(\d+)\r?$', serial, re.M)
        if int(view) == page_id}
    if len(parents) > 1:
        raise ValueError('conflicting browser page parents')
    return layout['focused'] == next(iter(parents), page_id)


def verify_display_rate(serial,page_id):
    output=target_output(serial)
    rates=[int(rate) for view,rate in re.findall(
        r'^AluminOS: current-browser display view=(\d+) output=\d+ refresh-millihz=(\d+)\r?$',serial,re.M)
        if int(view)==page_id]
    if not rates or rates[-1]!=output['refresh_millihz']:
        raise ValueError('browser scheduling rate does not match the selected output')
    return rates[-1]


def place_on_output(qmp,trace,serial,directory):
    import json
    output=target_output(serial)
    layout=trace.layouts.current
    if layout is None:raise ValueError('missing animation layout')
    view=layout['focused'];x,y,w,h=layout['windows'][view]
    ox,oy,ow,oh=output['rectangle']
    if w>ow-32 or h>oh-40:raise ValueError('animation window does not fit selected output')
    tx,ty=ox+(ow-w)//2,oy+40+(oh-40-h)//2
    if (x,y)!=(tx,ty):
        def send(events):qmp.call('input-send-event',{'events':events})
        send(point_events(x+20,y+18,layout['output']));time.sleep(.05)
        send([{'type':'btn','data':{'button':'left','down':True}}]);time.sleep(.05)
        send(point_events(tx+20,ty+18,layout['output']));time.sleep(.1)
        send([{'type':'btn','data':{'button':'left','down':False}}])
        deadline=time.monotonic()+10
        while True:
            trace.collect(force=True)
            current=trace.layouts.current
            if current and current['sequence']>layout['sequence'] and tuple(current['windows'].get(view,()))==(tx,ty,w,h):break
            if time.monotonic()>=deadline:raise ValueError('animation output transfer was not presented')
            time.sleep(.025)
    (directory/'browser-animation-output.json').write_text(json.dumps(dict(output=output,view=view,bounds=(tx,ty,w,h)),indent=2))
    return output


def page_scanouts(events, interaction, page_id, output_index):
    """Join immutable source identities to completed output commands.

    A published/ready image is not a scanout. Count only frames whose captured
    sources and submission precede completion; repeated images stay explicit.
    Clipped draws share an image identity and count once per completed frame.
    This is device presentation evidence, not a physical-monitor capture.
    """
    images={};frames={};completed=[]
    first,last=(interaction[k] for k in ('first_presentation_sequence','last_presentation_sequence'))
    for row in events:
        kind=row['kind'];key=(row['view'],row['operation'])
        if kind=='gpu-paint-image':
            image=row['detail']
            if image<=0 or image in images:raise ValueError('duplicate or invalid GPU image identity')
            images[image]=row['view']
        elif row['view']==output_index:
            if kind=='gpu-encode-start':
                if key in frames:raise ValueError('duplicate output encoding')
                frames[key]=dict(images=[],count=None,submitted=False)
            elif kind in ('gpu-source-image','gpu-source-count','gpu-submitted','gpu-presented'):
                frame=frames.get(key)
                if frame is None:
                    if row['sequence']<first:continue
                    raise ValueError('missing output encoding/source history')
                if kind=='gpu-source-image':
                    if frame['submitted'] or frame['count'] is not None:raise ValueError('late GPU source')
                    if row['detail'] not in images:raise ValueError('unknown GPU source image')
                    frame['images'].append(row['detail'])
                elif kind=='gpu-source-count':
                    if frame['count'] is not None or frame['submitted']:raise ValueError('duplicate or late GPU source count')
                    frame['count']=row['detail']
                elif kind=='gpu-submitted':
                    if frame['submitted']:raise ValueError('duplicate GPU submission')
                    frame['submitted']=True
                else:
                    if not frame['submitted'] or frame['count']!=len(frame['images']):
                        raise ValueError('incomplete GPU source evidence')
                    if first<=row['sequence']<=last:
                        page_images=frozenset(image for image in frame['images'] if images[image]==page_id)
                        completed.append((row,page_images))
                    del frames[key]
    if len(completed)<2:raise ValueError('missing completed page scanout interval')
    changes=[];previous=None;all_images=set();repeated=absent=0
    for row,sources in completed:
        if not sources:absent+=1
        elif sources==previous:repeated+=1
        else:changes.append(row)
        all_images.update(sources);previous=sources
    if any(b[0]['detail']<=a[0]['detail'] for a,b in zip(completed,completed[1:])):
        raise ValueError('device presentation clock regressed')
    duration=completed[-1][0]['detail']-completed[0][0]['detail']
    if duration<=0:raise ValueError('invalid device presentation interval')
    return dict(completed_frames=len(completed),page_image_changes=len(changes),
                distinct_page_images=len(all_images),repeated_page_frames=repeated,
                frames_without_page=absent,hardware_duration_ns=duration,
                page_change_intervals_per_second=(len(changes)-1)*1e9/duration if changes else 0,
                page_change_hardware_interval_ns=distribution([b['detail']-a['detail'] for a,b in zip(changes,changes[1:])]),
                scope='Immutable page images sampled by completed compositions on the selected output. Repeated sources are not new page frames; distinct image identity does not prove distinct pixel contents or physical-monitor correctness.')
