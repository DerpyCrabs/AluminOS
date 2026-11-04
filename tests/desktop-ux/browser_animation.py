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
    marks=[r for r in events if r['kind']=='user-mark' and r['view']==1 and r['operation']==STOPPED]
    if len(marks)!=1:raise ValueError('one acknowledged animation stop required')
    if any(r['sequence']>marks[0]['sequence'] for r in pulses(events)):
        raise ValueError('animation continued after stop acknowledgement')
    return marks[0]['sequence']


def pulses(events):
    return [r for r in events if r['kind']=='user-mark' and r['view']==1 and r['operation']==PULSE]


def summarize(events,interaction):
    rows=[r for r in events if interaction['first_presentation_sequence']<=r['sequence']<=interaction['last_presentation_sequence']]
    if not rows or any(b['sequence']!=a['sequence']+1 or b['guest_ns']<a['guest_ns'] for a,b in zip(rows,rows[1:])):
        raise ValueError('incomplete animation observation')
    raf=pulses(rows)
    shown=[r for r in rows if r['kind'] in ('presented','content-presented') and r['view']==1]
    if len(raf)<2 or len(shown)<2:raise ValueError('missing real browser animation/publication')
    span=rows[-1]['guest_ns']-rows[0]['guest_ns']
    for group in [raf,shown]:
        if (group[-1]['guest_ns']-group[0]['guest_ns'])*10<span*9:
            raise ValueError('browser animation did not span the interaction')
    return dict(raf_callbacks=len(raf),browser_publications=len(shown),
                raf_interval_ns=distribution([b['guest_ns']-a['guest_ns'] for a,b in zip(raf,raf[1:])]),
                publication_interval_ns=distribution([b['guest_ns']-a['guest_ns'] for a,b in zip(shown,shown[1:])]),
                scope='Real rAF execution and completed browser publication during interaction; callback timestamps are not scanout timestamps or a 60 FPS acceptance.')
