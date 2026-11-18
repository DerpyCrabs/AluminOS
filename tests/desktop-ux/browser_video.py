"""Real H264 playback: ordinary input, media milestones and final scanout pixels."""
import json
import re
import time
from pathlib import Path
from browser_animation import navigate
from scanout_drag import point_events
from window_progress import name_hash
URL='https://aluminos.test/browser-video'
FIXTURE=json.loads((Path(__file__).resolve().parents[2]/'xtask/fixtures/native-video-av720p60.json').read_text())
MIN_FRAMES=2*FIXTURE['frames']
NAMES=('ready','fullscreen-entered','playing','progress','ended','fullscreen-exited','replaying','replay-progress','paused','seeking','seeked','resumed','replay-ended','final-fullscreen')
MARKS={name:name_hash('aluminos.video.'+name) for name in (*NAMES,'error')}

def markers(events,name):
    return [e for e in events if e['kind']=='user-mark' and e['operation']==MARKS[name]]

def validate(events):
    if markers(events,'error'):raise ValueError('video element reported an error')
    stages=[]
    for name in NAMES:
        rows=markers(events,name)
        if len(rows)!=1:raise ValueError('missing/duplicate video stage: '+name)
        stages.append(rows[0])
    if len({e['view'] for e in stages})!=1:raise ValueError('video stages belong to different pages')
    media=[row for name,row in zip(NAMES,stages) if 'fullscreen' not in name]
    if any(b['sequence']<=a['sequence'] for a,b in zip(media,media[1:])):
        raise ValueError('video stages out of order')
    by_name=dict(zip(NAMES,stages))
    for first,middle,last in [('ready','fullscreen-entered','progress'),('ended','fullscreen-exited','replaying')]:
        if not by_name[first]['sequence']<by_name[middle]['sequence']<by_name[last]['sequence']:
            raise ValueError('fullscreen lifecycle out of order')
    if by_name['final-fullscreen']['sequence']<=by_name['replay-ended']['sequence']:raise ValueError('final fullscreen precedes replay end')
    shown=[e for e in events if by_name['playing']['sequence']<e['sequence']<by_name['ended']['sequence'] and e['view']==stages[0]['view'] and e['kind'] in ('presented','content-presented')]
    if len(shown)<2:raise ValueError('video playback lacks completed page publications')
    resumed=[e for e in events if by_name['resumed']['sequence']<e['sequence']<by_name['replay-ended']['sequence'] and e['view']==stages[0]['view'] and e['kind'] in ('presented','content-presented')]
    if len(resumed)<2:raise ValueError('resumed video lacks completed page publications')
    return dict(page_id=stages[0]['view'],stages=list(NAMES),marks=[e['sequence'] for e in stages],publications=len(shown),
        resumed_publications=len(resumed),
        scope='Real HTML video media events and completed page publications; hardware decode and pixels require separate evidence')

def validate_fullscreen(events,interaction,outputs):
    from frame_layout import Layouts
    page=interaction['view'];original=tuple(interaction['bounds'])
    begin=markers(events,'fullscreen-entered')[0]['sequence']
    end=markers(events,'ended')[0]['sequence']
    exited=markers(events,'fullscreen-exited')[0]['sequence']
    rectangles={tuple(o['rectangle']):index for index,o in outputs.items()}
    layouts=Layouts();full=[];restored=[]
    for event in events:
        layouts.observe(event)
        layout=layouts.current
        if layout is None or layout['sequence']!=event['sequence']:continue
        bounds=layout['windows'].get(page)
        if begin<=event['sequence']<end and bounds in rectangles and bounds!=original:
            full.append(dict(sequence=event['sequence'],bounds=bounds,output=rectangles[bounds]))
        if event['sequence']>exited and bounds==original:restored.append(event['sequence'])
    if not full or not restored:raise ValueError('missing completed fullscreen and restored output geometry')
    return dict(fullscreen=full,restored=restored,scope='Completed scanout layouts cover one configured physical output and restore the original window; not unique video-frame or pixel verification')

def validate_recording(path):
    # Collector.events is only the latest finite guest ring, not the run.
    # Replay/pause/seek can legitimately evict the initial ready/playing marks.
    events=[json.loads(line) for line in Path(path).read_text().splitlines()]
    events.sort(key=lambda row:row['sequence'])
    return validate(events)

def run(qmp,trace,interaction,directory,deadline,require_hda=True):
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
        from video_close import run as close_playing_video
        close_playing_video(qmp,trace,lambda:(directory/'serial.log').read_text(),directory,deadline,require_hda)
        navigate(qmp,collect,url=URL);wait('ready')
        page_id=markers(trace.events,'ready')[0]['view']
        layout=trace.layouts.current
        if layout is None or page_id not in layout['windows']:
            raise ValueError('video page lacks presented window geometry')
        interaction=dict(view=page_id,bounds=layout['windows'][page_id],extent=layout['output'])
        x,y,w,h=interaction['bounds']
        if w<720 or h<316:raise ValueError('browser viewport too small for video fixture')
        def click(dx):
            send(point_events(x+dx,y+36+40,interaction['extent']))
            send([{'type':'btn','data':{'button':'left','down':down}} for down in (True,False)])
        click(104);wait('ended')
        send([{'type':'key','data':{'down':down,'key':{'type':'qcode','data':'esc'}}} for down in (True,False)])
        wait('fullscreen-exited')
        while trace.layouts.current['windows'].get(page_id)!=interaction['bounds']:
            if time.monotonic()>=deadline:raise ValueError('fullscreen did not restore original window geometry')
            collect();time.sleep(.025)
        click(104);wait('replay-progress')
        click(280);wait('paused')
        click(456);wait('seeked')
        click(104);wait('replay-ended')
        click(632);wait('final-fullscreen')
        while trace.layouts.current['windows'].get(page_id)==interaction['bounds']:
            if time.monotonic()>=deadline:raise ValueError('final fullscreen lacks completed geometry')
            collect();time.sleep(.025)
        interaction['final_bounds']=trace.layouts.current['windows'][page_id]
        send(point_events(0,0,interaction['extent']));collect()
        result=validate_recording(trace.output/'events.jsonl')
        result['interaction']=interaction
        (directory/'browser-video-result.json').write_text(json.dumps(result,indent=2))
        return result
    finally:
        (directory/'browser-video-input.json').write_text(json.dumps(receipts,indent=2))

def verify_final_pixels(data,descriptor,interaction):
    if descriptor['format']!='BGRA8' or len(data)!=descriptor['bytes']:
        raise ValueError('invalid video scanout bytes')
    x,y,w,h=interaction['final_bounds'];width,height=descriptor['width'],descriptor['height']
    if (x,y,w,h)!=(0,0,width,height):raise ValueError('final fullscreen must cover captured output')
    # object-fit:contain preserves the source 16:9 aspect ratio. Verify all
    # quadrants and letterbox/chrome locations in the completed scanout.
    scale=min(w/FIXTURE['width'],h/FIXTURE['height'])
    vw,vh=FIXTURE['width']*scale,FIXTURE['height']*scale
    left,top=(w-vw)/2,(h-vh)/2
    colors=FIXTURE['final_rgb']
    points=[]
    for (dx,dy),rgb in zip(((40,30),(240,30),(40,150),(240,150)),colors):
        px=round(left+dx*vw/320);py=round(top+dy*vh/180);offset=py*descriptor['pitch']+px*4
        expected=(*reversed(rgb),255);actual=data[offset:offset+4]
        if any(abs(a-b)>12 for a,b in zip(actual,expected)):
            raise ValueError('final video quadrant mismatch at '+str((px,py))+': '+str(list(actual)))
        points.append(dict(x=px,y=py,bgra=list(actual)))
    if top>=2:
        for px,py in [(width//2,0),(width//2,height-1)]:
            offset=py*descriptor['pitch']+px*4
            if data[offset:offset+4]!=bytes((0,0,0,255)):raise ValueError('fullscreen letterbox contains chrome or wrong pixels')
    return dict(verified=True,points=points,scope='Final fullscreen H264 frame quadrants in completed GPU scanout; not physical monitor verification')


def validate_hardware(serial,require_hda=True):
    frames=[int(count) for count in re.findall(r'^AluminOS: VIDEO native-decoder closed frames=(\d+) backend=(?:vulkan|nvk) upload=0$',serial,re.M)]
    if not frames or max(frames)<MIN_FRAMES:
        raise ValueError(f'browser lacks a closed native Vulkan decoder covering two complete {FIXTURE["frames"]}-frame passes: {frames}')
    audio=[]
    for line in serial.splitlines():
        if not line.startswith('AluminOS: AUDIO HDA closed '):continue
        row=re.fullmatch(r'AluminOS: AUDIO HDA closed submitted=(\d+) nonzero=(\d+) played=(\d+) rate=48000 stopped=true healthy=true',line)
        if row is None:raise ValueError('HDA stream did not close healthy')
        submitted,nonzero,played=map(int,row.groups())
        if nonzero>submitted*2:raise ValueError('invalid HDA sample accounting')
        audio.append((submitted,nonzero,played))
    if (require_hda or audio) and (sum(row[2] for row in audio)<48000*7 or sum(row[1] for row in audio)<48000):
        raise ValueError('browser lacks nonzero PCM and HDA link progress covering replay')
    return dict(backend='vulkan',closed_decoder_frames=frames,cpu_uploads=0,hda_streams=audio,
                hda_verified=bool(audio),scope='Native Vulkan output and decoder teardown')
