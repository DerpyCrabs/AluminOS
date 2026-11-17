"""Ordinary wheel input and completed page publications across scroll extremes."""
import json
import time
from browser_animation import navigate
from scanout_drag import point_events
from window_progress import name_hash
URL='https://aluminos.test/browser-scroll'
NAMES=('ready','down','up','final')
MARKS={name:name_hash('aluminos.scroll.'+name) for name in NAMES}

def markers(events,name):
    return [e for e in events if e['kind']=='user-mark' and e['operation']==MARKS[name]]

def wheel_packets(direction):
    if direction not in ('up','down'):raise ValueError('invalid wheel direction')
    return [{'type':'btn','data':{'button':'wheel-'+direction,'down':down}} for down in (True,False)]

def validate(events):
    selected=[]
    for name in NAMES:
        rows=markers(events,name)
        if len(rows)!=1:raise ValueError('missing/duplicate scroll stage: '+name)
        selected.append(rows[0])
    if any(b['sequence']<=a['sequence'] for a,b in zip(selected,selected[1:])):
        raise ValueError('scroll stages out of order')
    page_id=selected[0]['view']
    if not page_id or any(e['view']!=page_id for e in selected):
        raise ValueError('scroll stages belong to different pages')
    span=[e for e in events if selected[0]['sequence']<=e['sequence']<=selected[-1]['sequence']]
    if any(b['sequence']!=a['sequence']+1 or b['guest_ns']<a['guest_ns'] for a,b in zip(span,span[1:])):
        raise ValueError('incomplete scroll observation')
    shown=[]
    for i,stage in enumerate(selected):
        end=selected[i+1]['sequence'] if i+1<len(selected) else float('inf')
        publications=[e for e in events if stage['sequence']<e['sequence']<end and e['view']==page_id and e['kind'] in ('presented','content-presented')]
        if not publications:raise ValueError('scroll stage lacks completed page presentation: '+NAMES[i])
        shown.append(publications[0]['sequence'])
    return dict(stages=NAMES,page_id=page_id,marks=[e['sequence'] for e in selected],presentations=shown,
                scope='Real wheel input, DOM scroll extremes and completed GPU/CPU page publication; pixel content requires final scanout inspection, not physical verification')

def run(qmp,trace,interaction,directory):
    receipts=[]
    def send(events):
        qmp.call('input-send-event',{'events':events});receipts.append(dict(host_ns=time.monotonic_ns(),events=events))
    def collect():trace.collect(force=True)
    def ready(name):
        rows=markers(trace.events,name)
        return len(rows)==1 and any(e['sequence']>rows[0]['sequence'] and e['view']==rows[0]['view'] and e['kind'] in ('presented','content-presented') for e in trace.events)
    def wait(name,direction=None):
        deadline=time.monotonic()+15
        while True:
            collect()
            if ready(name):return
            if time.monotonic()>=deadline:raise ValueError('scroll stage timeout: '+name)
            if direction:send(wheel_packets(direction))
            time.sleep(.025)
    try:
        navigate(qmp,collect,url=URL);wait('ready')
        x,y,w,h=interaction['bounds'];send(point_events(x+w//2,y+h//2,interaction['extent']))
        send([{'type':'btn','data':{'button':'left','down':down}} for down in (True,False)])
        for name,direction in [('down','down'),('up','up'),('final','down')]:wait(name,direction)
        # Keep the composited cursor outside the page samples in the final capture.
        send(point_events(0,0,interaction['extent']));collect()
        result=validate([json.loads(line) for line in (directory/'trace/events.jsonl').read_text().splitlines()])
        (directory/'browser-scroll-result.json').write_text(json.dumps(result,indent=2))
        return result
    finally:
        (directory/'browser-scroll-input.json').write_text(json.dumps(receipts,indent=2))


def verify_final_pixels(data,descriptor,interaction):
    if descriptor['format']!='BGRA8' or len(data)!=descriptor['bytes']:
        raise ValueError('invalid scroll scanout bytes')
    x,y,w,h=interaction['bounds'];width,height=descriptor['width'],descriptor['height']
    desktop_width,desktop_height=interaction['extent']
    # The retained GPU readback covers output zero; pointer coordinates cover
    # the whole desktop. A second output must not invalidate a contained window.
    if desktop_width<width or desktop_height<height or w<=0 or h<=36 or x<0 or y<0 or x+w>width or y+h>height:
        raise ValueError('scroll viewport outside scanout')
    points=[]
    for fy in (50,65,80):
        for fx in (25,50,75):
            px=x+w*fx//100;py=y+36+(h-36)*fy//100
            offset=py*descriptor['pitch']+px*4
            if data[offset:offset+4]!=bytes((0xb0,0x40,0x20,0xff)):
                raise ValueError('final scroll band is not blue at '+str((px,py)))
            points.append((px,py))
    return dict(verified=True,points=points,expected_bgra=[0xb0,0x40,0x20,0xff],
                scope='Nine interior pixels in the final completed GPU scanout match the bottom scroll band; not physical monitor verification')
