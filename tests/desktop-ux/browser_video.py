"""Real H264 playback: ordinary input, media milestones and final scanout pixels."""
import json
import time
from browser_animation import navigate
from scanout_drag import point_events
from window_progress import name_hash
URL='https://aluminos.test/browser-video'
NAMES=('ready','playing','progress','ended')
MARKS={name:name_hash('aluminos.video.'+name) for name in (*NAMES,'error')}

def markers(events,name):
    return [e for e in events if e['kind']=='user-mark' and e['view']==1 and e['operation']==MARKS[name]]

def validate(events):
    if markers(events,'error'):raise ValueError('video element reported an error')
    stages=[]
    for name in NAMES:
        rows=markers(events,name)
        if len(rows)!=1:raise ValueError('missing/duplicate video stage: '+name)
        stages.append(rows[0])
    if any(b['sequence']<=a['sequence'] for a,b in zip(stages,stages[1:])):
        raise ValueError('video stages out of order')
    shown=[e for e in events if stages[1]['sequence']<e['sequence']<stages[-1]['sequence'] and e['view']==1 and e['kind'] in ('presented','content-presented')]
    if len(shown)<2:raise ValueError('video playback lacks completed page publications')
    return dict(stages=list(NAMES),marks=[e['sequence'] for e in stages],publications=len(shown),
        scope='Real HTML video media events and completed page publications; hardware decode and pixels require separate evidence')

def run(qmp,trace,interaction,directory,deadline):
    receipts=[]
    def send(events):
        qmp.call('input-send-event',{'events':events})
        receipts.append(dict(host_ns=time.monotonic_ns(),events=events))
    def collect():trace.collect(force=True)
    def wait(name):
        while True:
            collect()
            if markers(trace.events,'error'):raise ValueError('video element reported an error')
            if markers(trace.events,name):return
            if time.monotonic()>=deadline:raise ValueError('video stage timeout: '+name)
            time.sleep(.025)
    try:
        navigate(qmp,collect,url=URL);wait('ready')
        x,y,w,h=interaction['bounds']
        if w<344 or h<316:raise ValueError('browser viewport too small for video fixture')
        send(point_events(x+104,y+36+40,interaction['extent']))
        send([{'type':'btn','data':{'button':'left','down':down}} for down in (True,False)])
        wait('ended');send(point_events(0,0,interaction['extent']));collect()
        result=validate(trace.events)
        (directory/'browser-video-result.json').write_text(json.dumps(result,indent=2))
        return result
    finally:
        (directory/'browser-video-input.json').write_text(json.dumps(receipts,indent=2))

def verify_final_pixels(data,descriptor,interaction):
    if descriptor['format']!='BGRA8' or len(data)!=descriptor['bytes']:
        raise ValueError('invalid video scanout bytes')
    x,y,w,h=interaction['bounds'];width,height=descriptor['width'],descriptor['height']
    if tuple(interaction['extent'])!=(width,height) or w<344 or h<316 or x<0 or y<0 or x+w>width or y+h>height:
        raise ValueError('video viewport outside scanout')
    # Frame 31: phase three rotates the original quadrants. Stay away from
    # chroma boundaries and the moving white square (source y=74..105).
    colors=((224,208,32),(224,32,32),(32,208,32),(32,32,224))
    points=[]
    for (dx,dy),rgb in zip(((40,30),(240,30),(40,150),(240,150)),colors):
        px=x+24+dx;py=y+36+80+dy;offset=py*descriptor['pitch']+px*4
        expected=(*reversed(rgb),255);actual=data[offset:offset+4]
        if any(abs(a-b)>12 for a,b in zip(actual,expected)):
            raise ValueError('final video quadrant mismatch at '+str((px,py))+': '+str(list(actual)))
        points.append(dict(x=px,y=py,bgra=list(actual)))
    return dict(verified=True,points=points,scope='Final H264 frame quadrants in completed GPU scanout; not physical monitor verification')
