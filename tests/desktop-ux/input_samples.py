"""Seat transaction timing, including deferred routing while scanout is pending."""
from scanout_samples import distribution


def summarize(events):
    gpu=any(r['kind']=='gpu-presented' for r in events)
    shown_kind='gpu-presented' if gpu else 'scanout-begun'
    stage_kind='gpu-capture-start' if gpu else 'scanout-stage-start'
    pending={};frames=[];incomplete=[];unpresented=0;producer_only=0
    for index,row in enumerate(events):
        kind=row['kind']
        if kind=='input':
            key=row['guest_ns']
            if key in pending:raise ValueError('ambiguous input timestamp')
            pending[key]=[index,{}]
        elif kind in ('input-routed','input-rendered','input-finished'):
            key=row['operation']
            if key not in pending:
                incomplete.append({'input_ns':key,'reason':'missing input observation'});continue
            begin,phases=pending[key]
            if kind in phases:raise ValueError('duplicate input phase')
            phases[kind]=row
            if kind!='input-finished':continue
            del pending[key]
            rows=events[begin:index+1]
            if any(b['sequence']!=a['sequence']+1 or b['guest_ns']<a['guest_ns'] for a,b in zip(rows,rows[1:])):
                incomplete.append({'input_ns':key,'reason':'trace gap or clock regression'});continue
            expected=['input-routed']+(['input-rendered'] if row['detail'] else [])+['input-finished']
            if list(phases)!=expected:
                incomplete.append({'input_ns':key,'reason':'missing or unordered input phases'});continue
            # Input can arrive while a previous frame is in flight. Only the
            # presentation submitted after this transaction was routed belongs
            # to it; the earlier completion still contributes to route latency.
            routed=phases['input-routed']
            presentation_rows=[r for r in rows if r['sequence']>routed['sequence']]
            counts=[r for r in rows if r['kind']=='input-output-count' and r['operation']==key]
            targets=[r for r in rows if r['kind']=='input-output' and r['operation']==key]
            if targets and not counts:raise ValueError('missing input output count')
            if counts:
                if not gpu or len(counts)!=1 or counts[0]['detail']!=len(targets) or len({r['view'] for r in targets})!=len(targets):
                    raise ValueError('invalid input output receipts')
                if not targets:unpresented+=1;continue
                pairs=[]
                for target in targets:
                    shown_rows=[r for r in presentation_rows if r['kind']==shown_kind and r['view']==target['view'] and r['operation']==target['detail']]
                    stages=[r for r in presentation_rows if r['kind']==stage_kind and r['view']==target['view'] and r['operation']==target['detail']]
                    if len(shown_rows)!=1 or len(stages)!=1:raise ValueError('missing or ambiguous input output presentation')
                    staged_one,shown_one=stages[0],shown_rows[0]
                    if not routed['guest_ns']<=staged_one['guest_ns']<=shown_one['guest_ns']<=counts[0]['guest_ns']<=target['guest_ns']<=row['guest_ns']:
                        raise ValueError('input output receipt order')
                    pairs.append((staged_one,shown_one))
                staged=min((p[0] for p in pairs),key=lambda r:r['guest_ns'])
                shown=max((p[1] for p in pairs),key=lambda r:r['guest_ns'])
                if routed['detail']!=row['detail']:raise ValueError('inconsistent input redraw')
            else:
                presentations=[r for r in presentation_rows if r['kind']==shown_kind and (not gpu or r['view']==0)]
                # GPU input can be routed while an older frame is still in flight.
                # New acknowledgements name the immutable snapshot that included
                # this input, including several transactions coalesced in one frame.
                frame=row['view'] if gpu else 0
                if frame:
                    presentations=[r for r in presentations if r['operation']==frame]
                    if not presentations:raise ValueError('missing acknowledged input frame')
                if not presentations:unpresented+=1;continue
                if len(presentations)!=1:raise ValueError('ambiguous input presentation')
                shown=presentations[0];routed=phases['input-routed']
                if routed['detail']!=row['detail']:raise ValueError('inconsistent input redraw')
                stages=[r for r in presentation_rows if r['kind']==stage_kind and (not gpu or r['view']==0)]
                if frame:stages=[r for r in stages if r['operation']==frame]
                if len(stages)!=1:raise ValueError('ambiguous input staging')
                staged=stages[0]
                if staged['operation']!=shown['operation']:raise ValueError('mixed input presentation frames')
            if not row['detail']:
                # A producer may share the tick with input that changed no
                # pixels. Require its completed acknowledgement, then exclude
                # this frame from input latency rather than inventing a sample.
                publications=[r for r in presentation_rows if r['kind'] in ('presented','content-presented') and r['view']!=0]
                if not publications or not routed['guest_ns']<=staged['guest_ns']<=shown['guest_ns']<=min(r['guest_ns'] for r in publications)<=row['guest_ns']:
                    raise ValueError('unattributed non-input presentation')
                producer_only+=1;unpresented+=1;continue
            rendered=phases['input-rendered']
            if not routed['guest_ns']<=rendered['guest_ns']<=staged['guest_ns']<=shown['guest_ns']<=row['guest_ns']:
                raise ValueError('input presentation order')
            frames.append(dict(input_sequence=rows[0]['sequence'],frame=shown['operation'],
                               route_ns=routed['guest_ns']-key,render_ns=rendered['guest_ns']-routed['guest_ns'],
                               prepare_ns=staged['guest_ns']-rendered['guest_ns'],
                               publish_ns=shown['guest_ns']-rendered['guest_ns'],
                               poll_to_observed_scanout_ns=shown['guest_ns']-key,
                               service_ns=row['guest_ns']-key))
            if counts:
                frames[-1]['output']=shown['view']
                frames[-1]['outputs']=[dict(output=r['view'],frame=r['detail']) for r in targets]
    incomplete.extend({'input_ns':key,'reason':'unfinished input transaction'} for key in pending)
    return dict(scope='Seat input poll to retirement of all explicitly affected outputs (older traces cover only the primary output); includes routing, excludes deferred DOM handling, host/device arrival and physical panel latency.',
                distributions={k:distribution([r[k] for r in frames]) for k in
                               ['route_ns','render_ns','prepare_ns','publish_ns','poll_to_observed_scanout_ns','service_ns']},
                frames=frames,unpresented=unpresented,producer_only_presentations=producer_only,incomplete=incomplete)
