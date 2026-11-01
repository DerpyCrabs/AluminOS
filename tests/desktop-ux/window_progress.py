"""Window execution progress from guest timestamps, never screenshot cadence."""
import json
from pathlib import Path
import time

PULSE_TAG = 0x57505247
WORK_TAG = 0x57574f52
MAX_GAP_NS = 100_000_000


def prepare(source, output):
    """A separate test fixture, never a runtime switch or a live frontend edit."""
    import flow
    source, output = Path(source).resolve(), Path(output).resolve()
    record = flow.prepare_backend(source/'backend', source/'dist/client', output, 32500)
    document = output/'dist/client/assets/browser-progress.html'
    if document.exists():raise ValueError('browser progress fixture collision')
    script = (Path(__file__).parent/'fixtures/window-progress.js').read_text()
    base = (Path(__file__).parent/'fixtures/browser.html').read_text()
    document.write_text(base+'<script>'+script+'</script>')
    document.chmod(0o444)
    record['frontend']['assets/browser-progress.html'] = flow.oracle.file_digest(document)
    record['policy'] = 'ordinary HTTPS browser document; standard User Timing marks and finite F8/F9 workloads'
    (output/'inputs.json').write_text(json.dumps(record, indent=2)+'\n')
    return record


def assess(events, worker, peer, operation, checkpoint=0, dropped=0):
    """Require peer progress *during* the stall, including both boundary gaps."""
    if worker == peer:
        raise ValueError('distinct windows required')
    rows = sorted((e for e in events if e['sequence'] > checkpoint), key=lambda e:e['sequence'])
    if dropped or not rows or [e['sequence'] for e in rows] != list(range(checkpoint+1, rows[-1]['sequence']+1)):
        raise ValueError('incomplete trace')
    work = [e for e in rows if e['view'] == worker and e['operation'] == operation
            and e['detail'] == (1 << 32) | WORK_TAG]
    starts = [e for e in work if e['kind'] == 'work-start']
    ends = [e for e in work if e['kind'] == 'work-end']
    if len(starts) != 1 or len(ends) != 1:
        raise ValueError('one completed workload interval required')
    start, end = starts[0]['guest_ns'], ends[0]['guest_ns']
    if starts[0]['sequence'] >= ends[0]['sequence'] or end - start < 500_000_000:
        raise ValueError('workload did not exercise a long task')
    pulses = [e['guest_ns'] for e in rows if e['view'] == peer
              and e['kind'] == 'animation-pulse' and e['detail'] == (1 << 32) | PULSE_TAG]
    if not any(t < start for t in pulses) or not any(t > end for t in pulses):
        raise ValueError('peer must be alive before and after workload')
    inside = sorted(t for t in pulses if start < t < end)
    points = [start, *inside, end]
    gap = max(b-a for a,b in zip(points, points[1:]))
    return {'worker':worker, 'peer':peer, 'operation':operation,
            'work_ms':(end-start)/1e6, 'peer_callbacks_during_work':len(inside),
            'max_peer_gap_ms':gap/1e6, 'budget_ms':MAX_GAP_NS/1e6,
            'passed':bool(inside) and gap <= MAX_GAP_NS,
            'measures':'JS/layout execution progress; does not certify scanout or buffer release'}


def name_hash(name):
    value=14695981039346656037
    for byte in name.encode():value=((value^byte)*1099511628211)&0xffffffffffffffff
    return value


def assess_browser(events,worker,peer,workload,checkpoint=0,dropped=0):
    operation=0xe0000001 if workload=='js' else 0xe0000002
    names={name_hash('aluminos.peer.pulse'):('animation-pulse',0,PULSE_TAG),
        name_hash(f'aluminos.work.{workload}.start'):('work-start',operation,WORK_TAG),
        name_hash(f'aluminos.work.{workload}.end'):('work-end',operation,WORK_TAG)}
    translated=[]
    for event in events:
        row=event.copy()
        if row['kind']=='user-mark' and row['operation'] in names:
            kind,op,tag=names[row['operation']]
            row.update(kind=kind,operation=op,detail=(1<<32)|tag)
        translated.append(row)
    result=assess(translated,worker,peer,operation,checkpoint,dropped)
    work=[e for e in translated if e['sequence']>checkpoint and e['view']==worker and e['operation']==operation and e['kind'] in ('work-start','work-end')]
    start,end=work[0]['guest_ns'],work[1]['guest_ns']
    pulses=[e for e in translated if e['sequence']>checkpoint and e['view']==peer and e['kind']=='animation-pulse']
    frames=[e for e in events if e['sequence']>checkpoint and e['view']==peer and e['kind']=='content-presented'
        and start<e['guest_ns']<end and any(start<p['guest_ns']<=e['guest_ns'] and p['sequence']<=e['operation']<e['sequence'] for p in pulses)]
    times=[start,*sorted(e['guest_ns'] for e in frames),end]
    gap=max(b-a for a,b in zip(times,times[1:]))
    result.update(workload=workload,peer_frames_during_work=len(frames),max_scanout_gap_ms=gap/1e6,
        passed=result['passed'] and bool(frames) and gap<=MAX_GAP_NS,
        measures='ordinary browser JS/layout progress and correlated compositor publication')
    return result


def run(flow):
    if flow.trace.collect(force=True) is None:
        raise ValueError('window progress requires guest observations')
    url='https://aluminos.test/assets/browser-progress.html'
    peer = flow.browser(url)['view']
    worker = flow.browser(url)['view']
    flow.focus(worker)
    # Keep the peer visible: a future occlusion optimisation must not turn this
    # into a test of background-tab throttling instead of independent windows.
    import oracle
    x,y,width,height = flow.bounds(worker)
    target_x = flow.frame[0]-width-32
    if target_x < flow.bounds(peer)[0]+flow.bounds(peer)[2]:
        raise ValueError('output too small for two visible test windows')
    flow.drag((x+24,y+18),(target_x+24,y+18))
    expected = (target_x,y,width,height)
    frame,_,_ = flow.wait('window-progress-side-by-side',
        lambda f,s,r:oracle.geometry_matches(oracle.focused_bounds(f),expected))
    flow.windows[worker]['bounds'] = oracle.focused_bounds(frame)
    results = []
    def dropped():
        return json.loads((flow.trace.output/'reads.jsonl').read_text().splitlines()[-1])['dropped']
    for key, workload in [('f8', 'js'), ('f9', 'layout')]:
        checkpoint = flow.trace.collect(force=True)
        lost_before = dropped()
        # Establish a live peer before input, then collect past the finite task.
        time.sleep(.3)
        flow.trace.collect(force=True)
        flow.key(key)
        deadline = time.monotonic() + 10
        result = None
        while time.monotonic() < deadline:
            flow.trace.collect(force=True)
            try:
                result = assess_browser(flow.trace.events, worker, peer, workload, checkpoint, dropped()-lost_before)
                break
            except ValueError:
                time.sleep(.05)
        if result is None:
            raise RuntimeError('window workload or peer observations missing; fixture required')
        results.append(result)
    # Retain failing measurements as well as successful ones before raising.
    (flow.out/'window-progress.json').write_text(json.dumps(results, indent=2)+'\n')
    flow.snapshot('window-progress-result', immediate=True)
    if not all(row['passed'] for row in results):
        raise AssertionError('slow window blocks peer; see window-progress.json')
    return results


if __name__ == '__main__':
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    prepare(args.source, args.output)


def assess_compositor(events, worker, workload, bounds, checkpoint=0, dropped=0):
    """Certify a complete scanout of requested geometry inside a real JS stall."""
    from frame_layout import Layouts
    rows=sorted((e for e in events if e['sequence']>checkpoint),key=lambda e:e['sequence'])
    if dropped or not rows or [e['sequence'] for e in rows]!=list(range(checkpoint+1,rows[-1]['sequence']+1)):
        raise ValueError('incomplete trace')
    marks=lambda name:[e for e in rows if e['view']==worker and e['kind']=='user-mark' and e['operation']==name_hash(name)]
    starts=marks(f'aluminos.work.{workload}.start');ends=marks(f'aluminos.work.{workload}.end')
    if len(starts)!=1 or len(ends)!=1:raise ValueError('one completed workload interval required')
    start,end=starts[0]['guest_ns'],ends[0]['guest_ns']
    if end-start<500_000_000:raise ValueError('long workload required')
    layouts=Layouts();presented=[]
    for row in rows:
        layouts.observe(row)
        current=layouts.current
        if row['kind']=='layout-end' and current is not None and current['sequence']==row['sequence']:
            if current['focused']==worker and current['windows'].get(worker)==tuple(bounds):presented.append(row)
    inside=[e for e in presented if start<e['guest_ns']<end]
    inputs=[e for e in rows if e['kind']=='input' and start<e['guest_ns']<end]
    first=inside[0] if inside else None
    preceding=[e for e in inputs if first and e['sequence']<first['sequence']]
    latency=None if not preceding else (first['guest_ns']-preceding[-1]['guest_ns'])/1e6
    return dict(worker=worker,workload=workload,work_ms=(end-start)/1e6,bounds=list(bounds),
        presented_during_work=bool(first),input_to_scanout_ms=latency,budget_ms=100,
        passed=latency is not None and latency<=100,
        measures='native window placement and scanout during an uninterrupted JS/layout task')


def run_compositor(flow):
    import oracle
    worker=flow.browser('https://aluminos.test/assets/browser-progress.html')['view']
    results=[]
    for key,workload in [('f8','js'),('f9','layout')]:
        flow.focus(worker)
        x,y,w,h=flow.bounds(worker)
        dx=80 if x+w+80<flow.frame[0] else -80
        expected=(x+dx,y+40,w,h)
        checkpoint=flow.trace.collect(force=True)
        lost=json.loads((flow.trace.output/'reads.jsonl').read_text().splitlines()[-1])['dropped']
        flow.key(key)
        deadline=time.monotonic()+5
        while time.monotonic()<deadline:
            flow.trace.collect(force=True)
            if any(e['sequence']>checkpoint and e['view']==worker and e['kind']=='user-mark'
                   and e['operation']==name_hash(f'aluminos.work.{workload}.start') for e in flow.trace.events):break
            time.sleep(.01)
        else:raise RuntimeError('workload did not start')
        flow.drag((x+20,y+18),(x+dx+20,y+58))
        result=None
        while time.monotonic()<deadline:
            flow.trace.collect(force=True)
            dropped=json.loads((flow.trace.output/'reads.jsonl').read_text().splitlines()[-1])['dropped']-lost
            try:result=assess_compositor(flow.trace.events,worker,workload,expected,checkpoint,dropped);break
            except ValueError:time.sleep(.02)
        if result is None:raise RuntimeError('workload did not finish or trace was incomplete')
        results.append(result)
        (flow.out/'compositor-progress.json').write_text(json.dumps(results,indent=2)+'\n')
        frame,_,_=flow.wait('compositor-'+workload,lambda f,s,r:oracle.geometry_matches(oracle.focused_bounds(f),expected))
        flow.windows[worker]['bounds']=oracle.focused_bounds(frame)
    if not all(row['passed'] for row in results):raise AssertionError('compositor stalled; see compositor-progress.json')
    return results
