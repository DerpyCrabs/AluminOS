"""Context surfaces: physical input, complete guest scanout and finite JS stalls."""
import json
from pathlib import Path
import time
from window_progress import name_hash

def prepare(source,output):
    import flow
    source,output=Path(source),Path(output)
    record=flow.prepare_backend(source/'backend',source/'dist/client',output,32500)
    document=output/'dist/client/assets/context-menu.html'
    document.write_text((Path(__file__).parent/'fixtures/browser.html').read_text()+'<script>'+(Path(__file__).parent/'fixtures/context-menu.js').read_text()+'</script>')
    document.chmod(0o444)
    record['frontend']['assets/context-menu.html']=flow.oracle.file_digest(document)
    (output/'inputs.json').write_text(json.dumps(record,indent=2)+'\n')

def assess_dismissal(events,view,checkpoint):
    from frame_layout import Layouts
    rows=[e for e in events if e['sequence']>checkpoint]
    if not rows or [e['sequence'] for e in rows]!=list(range(checkpoint+1,rows[-1]['sequence']+1)):raise ValueError('incomplete trace')
    def mark(name):return [e for e in rows if e['kind']=='user-mark' and e['view']==view and e['operation']==name_hash(name)]
    start,end=mark('aluminos.menu.work.start'),mark('aluminos.menu.work.end')
    if len(start)!=1 or len(end)!=1 or end[0]['guest_ns']-start[0]['guest_ns']<500_000_000:raise ValueError('one complete long task required')
    state=Layouts();state.sequence=checkpoint;closed=[]
    for event in rows:
        state.observe(event)
        if event['kind']=='layout-end' and state.current and not state.current['popups'] and start[0]['guest_ns']<event['guest_ns']<end[0]['guest_ns']:closed.append(state.current)
    if not closed:raise ValueError('menu did not disappear during blocked JS')
    frame=closed[0];inputs=[e for e in rows if e['kind']=='input' and start[0]['guest_ns']<e['guest_ns']<=frame['guest_ns']]
    if not inputs:raise ValueError('missing dismissal input')
    latency=(frame['guest_ns']-inputs[-1]['guest_ns'])/1e6
    if latency>100:raise ValueError('native dismissal exceeded 100 ms')
    return {'dismiss_ms':latency,'work_ms':(end[0]['guest_ns']-start[0]['guest_ns'])/1e6,'passed':True}

def run(flow):
    view=flow.browser('https://aluminos.test/assets/context-menu.html')['view']
    def wait(predicate,description,timeout=10):
        deadline=time.monotonic()+timeout
        while time.monotonic()<deadline:
            flow.trace.collect(force=True)
            state=flow.trace.layouts.current
            if state and predicate(state):return state
            time.sleep(.01)
        raise AssertionError(description)
    def count(n):return wait(lambda s:len(s['popups'])==n,f'expected {n} popup surfaces')
    def right(x,y):
        flow.point(x,y)
        for down in (True,False):flow.event([{'type':'btn','data':{'button':'right','down':down}}])
    right(flow.frame[0]-50,flow.frame[1]-50);count(1);flow.key('tab');count(0)
    x,y,w,h=flow.bounds(view)
    right(x+24,y+18);state=count(1)
    menu=next(iter(state['popups'].values()))
    assert menu[:2]==(x+24,y+18),('title menu anchor',menu)
    flow.snapshot('context-title',immediate=True)
    flow.key('ret');count(0)
    enlarged=wait(lambda s:s['windows'].get(view)!=(x,y,w,h),'maximize action did not change native bounds')['windows'][view]
    right(enlarged[0]+24,enlarged[1]+18);count(1);flow.key('ret');count(0)
    wait(lambda s:s['windows'].get(view)==(x,y,w,h),'restore action did not restore native bounds')
    right(x+30,y+80);count(1);flow.snapshot('context-browser',immediate=True)
    flow.click(x+5,y+5);count(0)
    # Keyboard focus returned to the browser after native dismissal.
    flow.key('f6');root=count(1)
    bounds=next(iter(root['popups'].values()))
    assert bounds[0]+bounds[2]>x+w, 'menu must escape the parent window clip'
    flow.key('right');count(2)
    flow.snapshot('context-submenu',immediate=True)
    flow.key('left');count(1);flow.key('right');count(2);flow.key('ret');count(0)
    wait(lambda s:any(e['kind']=='user-mark' and e['view']==view and e['operation']==name_hash('aluminos.menu.selected.9') for e in flow.trace.events),'nested action did not reach its parent')
    checkpoint=flow.trace.collect(force=True);flow.key('f7');count(1)
    wait(lambda s:any(e['sequence']>checkpoint and e['kind']=='user-mark' and e['operation']==name_hash('aluminos.menu.work.start') for e in flow.trace.events),'long task did not start')
    flow.key('esc');count(0)
    wait(lambda s:any(e['sequence']>checkpoint and e['kind']=='user-mark' and e['operation']==name_hash('aluminos.menu.work.end') for e in flow.trace.events),'long task did not finish')
    result=assess_dismissal(flow.trace.events,view,checkpoint)
    (flow.out/'context-menu.json').write_text(json.dumps(result,indent=2)+'\n')
    flow.snapshot('context-dismissed',immediate=True)
    flow.close(view)
    return result
