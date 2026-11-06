"""Start ordinary looping playback before publishing observation readiness."""
import json
import time
from browser_animation import navigate
from scanout_drag import point_events
from window_progress import name_hash


def prepare(qmp,trace,directory):
    deadline=time.monotonic()+20
    ready=name_hash('aluminos.audio-observe.ready');playing=name_hash('aluminos.audio-observe.playing');error=name_hash('aluminos.audio-observe.error')
    def collect():trace.collect(force=True)
    def wait(marker):
        while True:
            collect()
            if any(r['kind']=='user-mark' and r['operation']==error for r in trace.events):raise ValueError('audio observation media error')
            hits=[r for r in trace.events if r['kind']=='user-mark' and r['operation']==marker]
            if hits:return hits[-1]
            if time.monotonic()>=deadline:raise ValueError('audio observation did not start')
            time.sleep(.05)
    navigate(qmp,collect,url='https://aluminos.test/browser-audio-observation')
    page=wait(ready)['view'];layout=trace.layouts.current;x,y,_,_=layout['windows'][page]
    qmp.call('input-send-event',{'events':point_events(x+104,y+76,layout['output'])});collect();time.sleep(.025)
    qmp.call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':v}} for v in (True,False)]})
    proof=wait(playing)
    (directory/'audio-observation.json').write_text(json.dumps(dict(page=page,playing_sequence=proof['sequence'],audible_verified=False,scope='Looping native HTML video/audio started through ordinary input. Physical sound requires a human confirmation.'),indent=2))
    return None
