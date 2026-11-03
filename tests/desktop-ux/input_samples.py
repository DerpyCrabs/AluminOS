"""Synchronous seat transaction timing, exclusively in the guest CPU clock."""
from scanout_samples import distribution


def summarize(events):
    pending={};frames=[];incomplete=[];unpresented=0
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
            presentations=[r for r in rows if r['kind']=='scanout-begun']
            if not presentations:unpresented+=1;continue
            if len(presentations)!=1 or not row['detail']:raise ValueError('ambiguous input presentation')
            shown=presentations[0];routed=phases['input-routed'];rendered=phases['input-rendered']
            stages=[r for r in rows if r['kind']=='scanout-stage-start']
            if len(stages)!=1:raise ValueError('ambiguous input staging')
            staged=stages[0]
            if not routed['guest_ns']<=rendered['guest_ns']<=staged['guest_ns']<=shown['guest_ns']<=row['guest_ns']:
                raise ValueError('input presentation order')
            frames.append(dict(input_sequence=rows[0]['sequence'],frame=shown['operation'],
                               route_ns=routed['guest_ns']-key,render_ns=rendered['guest_ns']-routed['guest_ns'],
                               prepare_ns=staged['guest_ns']-rendered['guest_ns'],
                               publish_ns=shown['guest_ns']-rendered['guest_ns'],
                               poll_to_observed_scanout_ns=shown['guest_ns']-key,
                               service_ns=row['guest_ns']-key))
    incomplete.extend({'input_ns':key,'reason':'unfinished input transaction'} for key in pending)
    return dict(scope='Synchronous seat input poll to observed scanout; excludes deferred DOM handling, host/device arrival and physical panel latency.',
                distributions={k:distribution([r[k] for r in frames]) for k in
                               ['route_ns','render_ns','prepare_ns','publish_ns','poll_to_observed_scanout_ns','service_ns']},
                frames=frames,unpresented=unpresented,incomplete=incomplete)
