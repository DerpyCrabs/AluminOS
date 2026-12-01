"""Close an actively playing native browser view through ordinary chrome input."""
import json
import re
import time
from scanout_drag import point_events
from window_lifecycle import key_packet
from window_progress import name_hash
URL='https://aluminos.test/browser-video-close'
MARKS={n:name_hash('aluminos.video-close.'+n) for n in ('ready','playing','ended','error')}


def retirement(serial,view,require_hda=True):
    if f'shell-closed view={view} proof=1' not in serial:raise ValueError('missing acknowledged page retirement')
    frames=re.findall(r'^AluminOS: VIDEO native-decoder closed frames=(\d+) backend=(?:vulkan|nvk) upload=0$',serial,re.M)
    if len(frames)!=1 or not 0<int(frames[0])<240:raise ValueError('decoder was not closed during active playback')
    if not require_hda and "AluminOS: AUDIO HDA closed " not in serial:
        return dict(decoder_frames=int(frames[0]),audio=None)
    audio=re.findall(r'^AluminOS: AUDIO HDA closed submitted=(\d+) nonzero=(\d+) played=(\d+) rate=48000 stopped=true healthy=true$',serial,re.M)
    if len(audio)!=1 or any(int(n)<=0 for n in audio[0]):raise ValueError('active HDA stream was not retired healthy')
    return dict(decoder_frames=int(frames[0]),audio=dict(zip(('submitted','nonzero','played'),map(int,audio[0]))))


def run(qmp,trace,serial,directory,deadline,require_hda=True):
    receipts=[];offset=len(serial());initial=trace.layouts.current
    if initial is None:raise ValueError('missing initial window layout')
    original=dict(initial['windows']);primary=initial['focused']
    def save(value): (directory/'browser-video-close.json').write_text(json.dumps(dict(inputs=receipts,**value),indent=2))
    def send(events):
        receipts.append(dict(host_ns=time.monotonic_ns(),events=events));save(dict(verified=False))
        qmp.call('input-send-event',{'events':events});trace.collect(force=True)
    def wait(label,predicate):
        while True:
            trace.collect(force=True)
            if any(e['kind']=='user-mark' and e['operation']==MARKS['error'] for e in trace.events):raise ValueError('secondary video error')
            result=predicate(trace.layouts.current)
            if result:return result
            if 'gpu-stop-qualification requested' in serial()[offset:]:raise ValueError('guest stopped before video close stage: '+label)
            if time.monotonic()>=deadline:raise ValueError('video close timeout: '+label)
            time.sleep(.025)
    def click(x,y,extent):
        send(point_events(x,y,extent));time.sleep(.025)
        send([{'type':'btn','data':{'button':'left','down':v}} for v in (True,False)]);time.sleep(.1)
    def control(layout,key):
        x,y,w,h=layout['controls'][key];click(x+w//2,y+h//2,layout['output'])
    def marked(name,view):return any(e['kind']=='user-mark' and e['view']==view and e['operation']==MARKS[name] for e in trace.events)
    control(initial,3)
    launcher=wait('launcher',lambda l:l if l and 1 in l['controls'] and l['sequence']>initial['sequence'] else None)
    control(launcher,1);send(key_packet('ctrl','a'));time.sleep(.05)
    for c in URL:
        send(key_packet('shift','semicolon') if c==':' else key_packet({'.':'dot','/':'slash','-':'minus'}.get(c,c)));time.sleep(.02)
    send(key_packet('ret'))
    opened=wait('secondary',lambda l:l if l and len(set(l['windows'])-set(original))==1 else None)
    view=(set(opened['windows'])-set(original)).pop()
    records=re.findall(r'shell-created id=(\d+) view=(\d+)',serial()[offset:])
    if len(records)!=1:raise ValueError('ambiguous secondary browser creation')
    browser_view=int(records[0][1])
    wait('ready',lambda l:marked('ready',view))
    x,y,w,h=opened['windows'][view];click(x+104,y+76,opened['output'])
    wait('playing',lambda l:marked('playing',view))
    # The page is still playing; close via its visible native close button.
    if marked('ended',view):raise ValueError('secondary clip already ended before close')
    x,y,w,h=trace.layouts.current['windows'][view]
    click(x+w-20,y+18,opened['output'])
    def closed(layout):
        if not layout or set(layout['windows'])!=set(original):return None
        closed_serial = serial()[offset:]
        if require_hda and 'native-audio teardown worker-exit healthy=0' in closed_serial:
            raise ValueError('HDA playback worker failed during video close')
        try: proof=retirement(closed_serial,browser_view,require_hda)
        except ValueError:return None
        if tuple(layout['windows'][primary])!=tuple(original[primary]):raise ValueError('primary geometry changed during secondary retirement')
        return proof
    proof=wait('retirement',closed)
    save(dict(verified=True,primary=primary,closed_view=view,**proof,
              scope='Ordinary native close during active H264/AAC playback, decoder retirement and HDA retirement when configured, surviving primary layout. Subsequent primary playback verifies continued operation.'))
    return proof
