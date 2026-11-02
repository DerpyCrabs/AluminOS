#!/usr/bin/env python3
"""Reduce ordinary userflow evidence; times share the runner's monotonic clock."""
import argparse
import json
from pathlib import Path
import statistics
import guest_timing


def summarize(run):
    run=Path(run)
    result=json.loads((run/'vm/flow/result.json').read_text())
    actions={}
    action_file=run/'vm/flow/actions.jsonl'
    for line in action_file.read_text().splitlines() if action_file.exists() else []:
        row=json.loads(line)
        if actions.get(row['action_id'],{}).get('phase')=='finished':
            raise ValueError('action repeated after completion')
        actions[row['action_id']]=row
    requests=[]
    for line in (run/'gateway.log').read_text().splitlines():
        if not line.startswith('DERP-TIMING '):continue
        row=json.loads(line.removeprefix('DERP-TIMING '))
        if not row['start_ns']<=row['end_ns']:raise ValueError('request clock regressed')
        if row['headers_ns'] is not None and not row['start_ns']<=row['headers_ns']<=row['end_ns']:
            raise ValueError('invalid header timestamp')
        requests.append(row)
    trace=run/'vm/flow/trace'
    def jsonl(name):
        path=trace/name
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []
    events,reads=jsonl('events.jsonl'),jsonl('reads.jsonl')
    rows=[]
    for action in actions.values():
        passed=action.get('phase')=='finished' and action.get('status')=='passed'
        start=action['sent_ns'];end=action.get('capture_ns')
        relevant=[r for r in requests if end and start<=r['start_ns']<=end]
        complete=[r for r in relevant if r['complete'] and r['end_ns']<=end]
        rows.append({'name':action['name'],'status':action.get('status','incomplete'),
            'action_id':action['action_id'],'guest':guest_timing.summarize(action,events,reads),'content_upper_ms':action.get('action_to_content_upper_ms') if passed else None,
            'input_send_ms':(action['qmp_accepted_ns']-start)/1e6 if action.get('qmp_accepted_ns') else None,
            'first_request_after_input_ms':min((r['start_ns']-start)/1e6 for r in relevant) if relevant else None,
            'max_backend_headers_ms':max((r['headers_ns']-r['start_ns'])/1e6 for r in relevant if r['headers_ns'] is not None) if any(r['headers_ns'] is not None for r in relevant) else None,
            'last_response_to_capture_ms':(end-max(r['end_ns'] for r in complete))/1e6 if complete else None,
            'requests':relevant,'error':action.get('error'),'capture_path':action.get('capture_path')})
    groups={}
    for row in rows:
        group=groups.setdefault(row['name'],{'samples_ms':[],'failed':0})
        if row['content_upper_ms'] is None:group['failed']+=1
        else:group['samples_ms'].append(row['content_upper_ms'])
    for group in groups.values():
        values=group['samples_ms'];group['n']=len(values)
        if values:group.update(median_ms=statistics.median(values),min_ms=min(values),max_ms=max(values))
    scanout_groups={}
    for row in rows:
        duration=row['guest'].get('input_to_scanout_ms')
        if row['guest']['valid'] and duration is not None:scanout_groups.setdefault(row['name'],[]).append(duration)
    # PCM/audio checks have their own completion oracle, not a content revision.
    measured_rows=[row for row in rows if row['name'] in ('second-library','image-open','directory-Source','directory-CopyTarget','directory-root')]
    measured=bool(measured_rows) and all(row['guest']['valid'] and row['guest'].get('input_to_scanout_ms') is not None for row in measured_rows)
    return {'schema':2,'measurement_passed':measured,
            'scanout_groups':{name:{'n':len(v),'median_ms':statistics.median(v),'min_ms':min(v),'max_ms':max(v)} for name,v in scanout_groups.items()},'target':result['target'],'stages':[{k:s.get(k) for k in ('stage','status','error')} for s in result['stages']],
            'actions':rows,'groups':groups,'observer_wall_ms':result.get('sampling_totals_ms'),
            'interpretation':'Content times are first qualified capture upper bounds including input pacing and sampling. Backend headers measure only the host gateway upstream request. Last-response-to-capture also includes guest parsing, rendering and observation delay; it is not pure rendering time.'}


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('run',type=Path)
    args=parser.parse_args();value=summarize(args.run)
    (args.run/'userflow-summary.json').write_text(json.dumps(value,indent=2)+'\n')
    print(json.dumps(value['groups'],indent=2))
