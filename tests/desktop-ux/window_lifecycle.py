"""Exercise native browser chrome using completed layouts and ordinary input."""
import json
import re
import time
from pathlib import Path
from scanout_drag import point_events


def resize_target(bounds):
    x,y,w,h=bounds
    if w<320 or h<240:raise ValueError('window too small for resize qualification')
    return (x,y,w-96,h-64)


def transfer_target(bounds,outputs):
    x,y,w,h=bounds
    for ox,oy,ow,oh in outputs:
        if ox<=x+w//2<ox+ow and oy<=y+h//2<oy+oh:continue
        if w<=ow and h<=oh-40:
            return (ox+min(32,(ow-w)//2),oy+40+min(32,(oh-40-h)//2),w,h)
    raise ValueError('no other monitor fits transfer qualification window')


def key_packet(*names):
    def key(n,down):return {'type':'key','data':{'down':down,'key':{'type':'qcode','data':n}}}
    return [key(n,True) for n in names]+[key(n,False) for n in reversed(names)]


def run(qmp,trace,serial,directory,url="https://aluminos.test/shell-navigation/pending"):
    directory=Path(directory);receipts=[];stages=[]
    def save():
        (directory/'window-lifecycle.json').write_text(json.dumps(dict(url=url,stages=stages,inputs=receipts),indent=2))
    def send(events):
        receipts.append(dict(host_ns=time.monotonic_ns(),events=events));save()
        qmp.call('input-send-event',{'events':events})
    def wait(name,predicate):
        deadline=time.monotonic()+25
        while True:
            trace.collect(force=True)
            layout=trace.layouts.current
            if layout is not None and predicate(layout):
                stages.append(dict(name=name,layout=layout));save();return layout
            if time.monotonic()>deadline:raise ValueError('window lifecycle timeout: '+name)
            time.sleep(.05)
    def click(x,y,extent):
        send(point_events(x,y,extent));time.sleep(.05)
        send([{'type':'btn','data':{'button':'left','down':v}} for v in (True,False)])
        time.sleep(.1)
    def control(layout,number):
        if number not in layout['controls']:raise ValueError('missing presented shell control')
        x,y,w,h=layout['controls'][number];click(x+w//2,y+h//2,layout['output'])
    def resize(view,layout,target,name):
        x,y,w,h=layout['windows'][view];tx,ty,tw,th=target
        if (x,y)!=(tx,ty):raise ValueError('resize must preserve position')
        point=(x+w-6,y+h-6);end=(point[0]+tw-w,point[1]+th-h)
        send(point_events(*point,layout['output']));time.sleep(.05)
        send([{'type':'btn','data':{'button':'left','down':True}}]);time.sleep(.05)
        send(point_events(*end,layout['output']));time.sleep(.1)
        send([{'type':'btn','data':{'button':'left','down':False}}])
        return wait(name,lambda l:tuple(l['windows'].get(view,()))==tuple(target) and l['sequence']>layout['sequence'])
    def move(view,layout,target,name):
        x,y,w,h=layout['windows'][view];tx,ty,tw,th=target
        if (w,h)!=(tw,th):raise ValueError('move must preserve window size')
        send(point_events(x+20,y+18,layout['output']));time.sleep(.05)
        send([{'type':'btn','data':{'button':'left','down':True}}]);time.sleep(.05)
        send(point_events(tx+20,ty+18,layout['output']));time.sleep(.1)
        send([{'type':'btn','data':{'button':'left','down':False}}])
        return wait(name,lambda l:tuple(l['windows'].get(view,()))==tuple(target) and l['sequence']>layout['sequence'])
    initial=wait('initial',lambda l:l['focused'] in l['windows'])
    original=dict(initial['windows']);primary=initial['focused'];bounds=original[primary]
    smaller=resize(primary,initial,resize_target(bounds),'primary-resized')
    restored=resize(primary,smaller,bounds,'primary-restored')
    outputs=[tuple(map(int,m)) for m in re.findall(r'^AluminOS: browser-native gpu-output index=[0-9]+ x=([0-9]+) y=([0-9]+) width=([0-9]+) height=([0-9]+)\r?$',serial(),re.M)]
    transferred=None
    if len(outputs)>1:
        transferred=transfer_target(bounds,outputs)
        restored=move(primary,restored,transferred,'primary-other-monitor')
        restored=move(primary,restored,bounds,'primary-original-monitor')
    control(restored,3)
    launcher=wait('launcher',lambda l:1 in l['controls'] and l['sequence']>restored['sequence'])
    control(launcher,1);send(key_packet('ctrl','a'));time.sleep(.1)
    offset=len(serial())
    for char in url:
        send(key_packet('shift','semicolon') if char==':' else key_packet({'.':'dot','/':'slash','-':'minus'}.get(char,char)))
        time.sleep(.03)
    send(key_packet('ret'))
    opened=wait('secondary-overlap',lambda l:len(set(l['windows'])-set(original))==1 and len(l['windows'])==len(original)+1)
    secondary=(set(opened['windows'])-set(original)).pop()
    records=re.findall(r'shell-created id=(\d+) view=(\d+)',serial()[offset:])
    if len(records)!=1:raise ValueError('ambiguous secondary browser creation')
    browser_view=int(records[0][1]);a=opened['windows'][secondary];b=opened['windows'][primary]
    if not(a[0]<b[0]+b[2] and b[0]<a[0]+a[2] and a[1]<b[1]+b[3] and b[1]<a[1]+a[3]):
        raise ValueError('secondary browser did not overlap primary')
    smaller=resize(secondary,opened,resize_target(a),'secondary-resized')
    offset=len(serial());x,y,w,h=smaller['windows'][secondary]
    click(x+w-20,y+18,smaller['output'])
    closed=wait('secondary-closed',lambda l:set(l['windows'])==set(original) and
        f'shell-closed view={browser_view} proof=1' in serial()[offset:] and l['sequence']>smaller['sequence'])
    if url.endswith('/shell-navigation/pending') and not re.search(rf'Shell retirement cancel view={browser_view} requests=[1-9][0-9]* controllers=',serial()[offset:]):
        raise ValueError('pending navigation was not live at close')
    if tuple(closed['windows'][primary])!=tuple(bounds):raise ValueError('primary geometry changed after secondary close')
    result=dict(verified=True,primary=primary,secondary=secondary,browser_view=browser_view,monitor_transfer=transferred is not None,
                first_sequence=initial['sequence'],last_sequence=closed['sequence'],
                scope='Presented resize/restore, overlapping secondary browser and acknowledged close through native input. Physical pixels require separate observation.')
    (directory/'window-lifecycle-result.json').write_text(json.dumps(result,indent=2));return result
