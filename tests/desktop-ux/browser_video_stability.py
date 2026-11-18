"""One continuous three-minute video; no browser loop, seek or decoder restart."""
import json
import re
import time
from browser_animation import navigate
from browser_video import markers, verify_final_pixels
from frame_layout import Layouts
from scanout_drag import point_events
from scanout_samples import distribution

NAMES=('ready','fullscreen-entered','playing','progress','ended')


def validate(events):
    stages={name:markers(events,name) for name in NAMES}
    if markers(events,'error') or any(len(v)!=1 for v in stages.values()):
        raise ValueError('incomplete continuous video lifecycle')
    if len({v[0]['view'] for v in stages.values()})!=1:raise ValueError('ambiguous video page')
    if not stages['ready'][0]['sequence']<stages['fullscreen-entered'][0]['sequence']<stages['progress'][0]['sequence']<stages['ended'][0]['sequence']:
        raise ValueError('continuous fullscreen lifecycle out of order')
    if not stages['ready'][0]['sequence']<stages['playing'][0]['sequence']<stages['progress'][0]['sequence']:raise ValueError('continuous playback milestones out of order')
    if markers(events,'fullscreen-exited'):raise ValueError('continuous video left fullscreen')
    return dict(page_id=stages['ready'][0]['view'],stages=list(NAMES))


def validate_fullscreen(events,interaction,outputs):
    page=interaction['view'];begin=markers(events,'fullscreen-entered')[0]['sequence'];end=markers(events,'ended')[0]['sequence']
    rectangles={tuple(o['rectangle']):index for index,o in outputs.items()};layouts=Layouts();shown=[]
    for event in events:
        layouts.observe(event);layout=layouts.current
        if layout is None or layout['sequence']!=event['sequence'] or not begin<=event['sequence']<end:continue
        bounds=layout['windows'].get(page)
        if bounds not in rectangles:
            if shown:raise ValueError('video lost fullscreen during continuous playback')
            continue
        shown.append(dict(sequence=event['sequence'],bounds=bounds,output=rectangles[bounds]))
    if not shown:raise ValueError('missing completed fullscreen layout')
    return dict(fullscreen=shown)


def run(qmp,trace,interaction,directory,deadline):
    def collect():trace.collect(force=True)
    def wait(name):
        while True:
            collect()
            if markers(trace.events,'error'):raise ValueError('continuous video element error')
            if markers(trace.events,name):return
            if 'gpu-stop-qualification requested' in (directory/'serial.log').read_text():raise ValueError('guest stopped before continuous video '+name)
            if time.monotonic()>=deadline:raise ValueError('continuous video timeout: '+name)
            time.sleep(.05)
    navigate(qmp,collect,url='https://aluminos.test/browser-video-stability');wait('ready')
    page=markers(trace.events,'ready')[0]['view'];layout=trace.layouts.current
    bounds=layout['windows'][page];x,y,w,h=bounds
    interaction=dict(view=page,bounds=bounds,extent=layout['output'])
    qmp.call('input-send-event',{'events':point_events(x+104,y+76,layout['output'])});collect();time.sleep(.025)
    qmp.call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':v}} for v in (True,False)]})
    wait('ended');interaction['final_bounds']=trace.layouts.current['windows'][page]
    qmp.call('input-send-event',{'events':point_events(0,0,layout['output'])});collect()
    events=[json.loads(line) for line in (trace.output/'events.jsonl').read_text().splitlines()]
    result=validate(events);result['interaction']=interaction
    (directory/'browser-video-result.json').write_text(json.dumps(result,indent=2))
    return result


def validate_hardware(serial):
    frames=[int(v) for v in re.findall(r'^AluminOS: VIDEO native-decoder closed frames=(\d+) backend=(?:vulkan|nvk) upload=0$',serial,re.M)]
    if frames!=[10800]:raise ValueError('continuous playback recreated decoder or lost decoded frames')
    audio=re.findall(r'^AluminOS: AUDIO HDA closed submitted=(\d+) nonzero=(\d+) played=(\d+) rate=48000 stopped=true healthy=true$',serial,re.M)
    if len(audio)!=1 or int(audio[0][0])<8640000 or int(audio[0][2])<8640000 or int(audio[0][1])<8640000:
        raise ValueError('continuous HDA playback was incomplete or restarted')
    return dict(decoded_frames=frames[0],audio_submitted=int(audio[0][0]),audio_nonzero=int(audio[0][1]),audio_played=int(audio[0][2]),cpu_uploads=0)


def measurements(scanouts,serial):
    frames=scanouts['frames']
    if any(r['media_ns'] is None for r in frames):raise ValueError('continuous scanout lacks video')
    if scanouts['media_duration_ns']<179000000000:raise ValueError('video presentation did not span 180 seconds')
    windows=[]
    for start in range(20,180,10):
        rows=[r for r in frames if start*10**9<=r['media_ns']<(start+10)*10**9]
        if not rows or any(not r['audio_advancing'] for r in rows):raise ValueError('missing continuous audio clock coverage')
        windows.append(dict(start_seconds=start,unique_frames=len({r['video'] for r in rows}),av_lag_ns=distribution([r['observed_av_lag_ns'] for r in rows]),absolute_av_lag_ns=distribution([abs(r['observed_av_lag_ns']) for r in rows])))
    memory=[dict(ns=int(n),heap=int(h),mapped=int(m),sysmem=int(s),vram=int(v)) for n,h,m,s,v in re.findall(r'^AluminOS: browser-native video-memory ns=(\d+) heap=(\d+) mapped=(\d+) sysmem=(\d+) vram=(\d+)$',serial,re.M)]
    # Use the guest sample clock, never the independent display clock.
    first=[r for r in frames if 20*10**9<=r['media_ns']<30*10**9]
    last=[r for r in frames if 170*10**9<=r['media_ns']<180*10**9]
    def guest_time(row):return row['retirement_observed_ns']
    buckets=[]
    for rows in (first,last):
        samples=[r for r in memory if guest_time(rows[0])<=r['ns']<=guest_time(rows[-1])]
        if len(samples)<8:raise ValueError('insufficient memory observations')
        buckets.append({key:dict(min=min(r[key] for r in samples),max=max(r[key] for r in samples)) for key in ('heap','mapped','sysmem','vram')})
    failures=[]
    if scanouts['distinct_decoded_frames']<10692:failures.append('more than 1% video frames were not presented')
    if any(w['unique_frames']<594 for w in windows):failures.append('steady video window below 99% of 60 fps')
    drift=windows[-1]['av_lag_ns']['p50']-windows[0]['av_lag_ns']['p50']
    if abs(drift)>16666667:failures.append('A/V lag drift exceeded one video frame')
    if any(w['absolute_av_lag_ns']['p95']>80000000 for w in windows):failures.append('A/V lag p95 exceeded 80 ms')
    if any(buckets[1][k]['min']>buckets[0][k]['max'] for k in buckets[0]):failures.append('final memory floor exceeded the initial steady envelope')
    return dict(verified=not failures,failures=failures,windows=windows,av_lag_drift_ns=drift,
                initial_memory=buckets[0],final_memory=buckets[1],memory=memory,
                scope='180-second single-decoder playback; software audio-clock lag and live allocation observations. Memory envelope comparison covers this run, not an unbounded leak guarantee; physical sound remains separate.')
