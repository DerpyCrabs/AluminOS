"""One uninterrupted video; no browser loop, seek or decoder restart."""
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


def validate_hardware(serial, seconds=180, audio_backend="hda"):
    frames=[int(v) for v in re.findall(r'^AluminOS: VIDEO native-decoder closed frames=(\d+) backend=(?:vulkan|nvk) upload=0$',serial,re.M)]
    if frames!=[seconds * 60]:raise ValueError('continuous playback recreated decoder or lost decoded frames')
    if audio_backend == "hda":
        audio=re.findall(r'^AluminOS: AUDIO HDA closed submitted=(\d+) nonzero=(\d+) played=(\d+) rate=48000 stopped=true healthy=true$',serial,re.M)
    elif audio_backend == "usb":
        audio=[(submitted, nonzero, completed) for submitted, completed, nonzero in re.findall(
            r'^AluminOS: browser-native USB audio closed submitted=(\d+) completed=(\d+) nonzero=(\d+) result=0 clock=transfer$',serial,re.M)]
        timing=re.findall(r'^AluminOS: browser-native USB audio timing periods=(\d+) .*? underruns=(\d+) restarts=(\d+) [^\n]*?clock=transfer$',serial,re.M)
        if len(timing)!=1 or len(audio)!=1:
            raise ValueError('USB audio timing or retirement missing')
        periods,empty_events,restarts=map(int,timing[0])
        submitted,_,completed=map(int,audio[0])
        if completed!=submitted or completed!=periods*480:
            raise ValueError('USB output retired an incomplete queue')
        # A drained 10-ms period contains ten 1-ms isochronous packets.
        # An empty event after the final packet cannot interrupt playback.
        terminal=re.findall(r'first_empty_packets=Some\((\d+)\) clock=transfer$',serial,re.M)
        if restarts or (empty_events and not (empty_events==1 and terminal==[str(periods*10)])):
            raise ValueError('USB audio queue emptied during playback')
    else:
        raise ValueError('unknown playback backend')
    if len(audio)!=1 or min(map(int,audio[0])) < seconds * 48000:
        raise ValueError(f'continuous {audio_backend} playback was incomplete or restarted')
    submitted,nonzero,played=map(int,audio[0])
    if nonzero > submitted * 2:
        raise ValueError('impossible stereo sample count')
    return dict(decoded_frames=frames[0],audio_backend=audio_backend,audio_submitted=submitted,
                audio_nonzero=nonzero,audio_played=played,cpu_uploads=0)


def measurements(scanouts,serial,seconds=180):
    frames=scanouts['frames']
    if any(r['media_ns'] is None for r in frames):raise ValueError('continuous scanout lacks video')
    if scanouts['media_duration_ns']<(seconds - 1) * 10**9:raise ValueError('video presentation did not cover the complete timeline')
    windows=[]
    for start in range(20,seconds,10):
        rows=[r for r in frames if start*10**9<=r['media_ns']<(start+10)*10**9]
        if not rows or any(not r['audio_advancing'] for r in rows):raise ValueError('missing continuous audio clock coverage')
        windows.append(dict(start_seconds=start,unique_frames=len({r['video'] for r in rows}),av_lag_ns=distribution([r['observed_av_lag_ns'] for r in rows]),absolute_av_lag_ns=distribution([abs(r['observed_av_lag_ns']) for r in rows])))
    memory=[dict(ns=int(n),heap=int(h),mapped=int(m),sysmem=int(s),vram=int(v)) for n,h,m,s,v in re.findall(r'^AluminOS: browser-native video-memory ns=(\d+) heap=(\d+) mapped=(\d+) sysmem=(\d+) vram=(\d+)$',serial,re.M)]
    # Map each media window to the guest retirement clock before matching
    # allocator observations. A gap in the middle invalidates the run too.
    cursor = 0
    for window in windows:
        start = window['start_seconds'] * 10**9
        rows = [r for r in frames if start <= r['media_ns'] < start + 10**10]
        begin, end = rows[0]['retirement_observed_ns'], rows[-1]['retirement_observed_ns']
        while cursor < len(memory) and memory[cursor]['ns'] < begin:
            cursor += 1
        first = cursor
        while cursor < len(memory) and memory[cursor]['ns'] <= end:
            cursor += 1
        samples = memory[first:cursor]
        times = [begin, *(r['ns'] for r in samples), end]
        if len(samples) < 8 or any(b-a > 2_000_000_000 or b < a for a,b in zip(times,times[1:])):
            raise ValueError(f"insufficient memory observations at {window['start_seconds']} seconds")
        window['memory'] = {key:dict(min=min(r[key] for r in samples),max=max(r[key] for r in samples))
                            for key in ('heap','mapped','sysmem','vram')}
    initial, final = windows[0]['memory'], windows[-1]['memory']
    failures=[]
    if scanouts['distinct_decoded_frames']<seconds * 60 * 99 // 100:failures.append('more than 1% video frames were not presented')
    if any(w['unique_frames']<594 for w in windows):failures.append('steady video window below 99% of 60 fps')
    drift=windows[-1]['av_lag_ns']['p50']-windows[0]['av_lag_ns']['p50']
    if abs(drift)>16666667:failures.append('A/V lag drift exceeded one video frame')
    if any(w['absolute_av_lag_ns']['p95']>80000000 for w in windows):failures.append('A/V lag p95 exceeded 80 ms')
    if any(final[k]['min']>initial[k]['max'] for k in initial):failures.append('final memory floor exceeded the initial steady envelope')
    return dict(verified=not failures,failures=failures,windows=windows,av_lag_drift_ns=drift,
                initial_memory=initial,final_memory=final,memory=memory,
                scope=f'{seconds}-second single-decoder playback; software audio-clock lag and live allocation observations. Memory envelope comparison covers this run, not an unbounded leak guarantee; physical sound remains separate.')


def verify_physical(events, serial, *, seconds, audio_backend):
    from video_scanouts import summarize
    lifecycle = validate(events)
    page = lifecycle['page_id']
    start = markers(events, 'fullscreen-entered')[0]['sequence']
    stop = markers(events, 'ended')[0]['sequence']
    modes = re.findall(r'^AluminOS: browser-native gpu-output index=(\d+) x=(\d+) y=(\d+) width=(\d+) height=(\d+)$', serial, re.M)
    outputs = {int(index): {'rectangle': tuple(map(int, rect))} for index, *rect in modes}
    layout = validate_fullscreen(events, {'view': page}, outputs)['fullscreen'][0]
    scanouts = summarize(events, page, layout['output'], max(start, layout['sequence']), stop)
    stability = measurements(scanouts, serial, seconds)
    hardware = validate_hardware(serial, seconds, audio_backend)
    if not re.search(r'^AluminOS: VIDEO device retired decoders=0 pools=0 snapshot-bytes=0$', serial, re.M):
        raise ValueError('missing final retirement of decoder surfaces')
    return dict(lifecycle=lifecycle, hardware=hardware, output=outputs[layout['output']],
                distinct_frames=scanouts['distinct_decoded_frames'], stability=stability)


if __name__ == '__main__':
    import argparse
    from pathlib import Path
    parser = argparse.ArgumentParser(description='Verify a physical five-minute playback capture')
    parser.add_argument('events', type=Path, help='JSONL from remote_control.py video-events')
    parser.add_argument('serial', type=Path, help='journal of the same boot, including shutdown')
    parser.add_argument('output', type=Path)
    parser.add_argument('--audio-backend', required=True, choices=('usb','hda'))
    args = parser.parse_args()
    with args.events.open() as stream:
        events = [json.loads(line) for line in stream]
    report = verify_physical(events, args.serial.read_text(), seconds=300, audio_backend=args.audio_backend)
    args.output.write_text(json.dumps(report,indent=2))
    if not report['stability']['verified']:
        raise SystemExit('; '.join(report['stability']['failures']))
