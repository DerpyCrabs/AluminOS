"""Correlate guest model revisions with the actual compositor publication."""
def layout_presented_after(events, checkpoint, target):
    from frame_layout import Layouts
    layouts=Layouts()
    inputs=[e for e in events if e['sequence']>checkpoint and e['kind']=='input']
    if not inputs:return None
    for event in events:
        if event['sequence']<=inputs[0]['sequence']:continue
        layouts.observe(event)
        current=layouts.current
        if current is None or current['sequence']!=event['sequence']:continue
        bounds=current['windows'].get(target['view'])
        if bounds is None or any(abs(a-b)>2 for a,b in zip(bounds,target['bounds'])):continue
        if current['focused']!=target['focused']:continue
        return event
    return None


def presented_after(events, checkpoint, view, kind):
    fresh=[e for e in events if e['sequence']>checkpoint]
    inputs=[e for e in fresh if e['kind']=='input']
    if not inputs:return None
    fresh=[e for e in fresh if e['sequence']>=inputs[0]['sequence']]
    admitted={e['view'] for e in fresh if e['kind']=='view-create'}
    starts={(e['view'],e['operation'],e['detail']) for e in fresh if e['kind']=='operation-start'}
    for ready in fresh:
        if ready['kind']!='content-ready' or ready['detail']>>32!=kind:continue
        if view is not None and ready['view']!=view:continue
        if view is None and ready['view'] not in admitted:continue
        if (ready['view'],ready['operation'],ready['detail']) not in starts:continue
        for frame in fresh:
            if (frame['kind']=='content-presented' and frame['view']==ready['view']
                    and ready['sequence']<=frame['operation']<frame['sequence']
                    and frame['guest_ns']>=ready['guest_ns']):
                return ready,frame
    return None


def summarize(action, events, reads):
    lo,hi=action.get('trace_sequence_before'),action.get('trace_sequence_after')
    if lo is None or hi is None:return {'valid':False,'reason':'missing trace checkpoint'}
    selected=[e for e in events if lo<e['sequence']<=hi]
    sequences={e['sequence'] for e in selected}
    missing=hi-lo-len(sequences)
    before=[r for r in reads if r['sequence']==lo]
    after=[r for r in reads if r['sequence']==hi]
    dropped=after[-1]['dropped']-before[0]['dropped'] if before and after else None
    if missing or dropped is None or dropped or hi<lo:
        return {'valid':False,'reason':'incomplete trace','missing_events':missing,'dropped_events':dropped}
    if action.get('status')!='passed':return {'valid':False,'reason':'action did not pass visual oracle'}
    inputs=[e for e in selected if e['kind']=='input']
    if not inputs:return {'valid':False,'reason':'no guest input'}
    origin=inputs[0]['guest_ns'];view=action.get('view')
    own=[e for e in selected if e['view']==view and e['sequence']>=inputs[0]['sequence']]
    if any(e['guest_ns']<origin for e in own):return {'valid':False,'reason':'event precedes input'}
    relative=lambda e:(e['guest_ns']-origin)/1e6
    operations={};finished=[]
    for e in own:
        key=(e['operation'],e['detail'])
        if e['kind']=='operation-start':operations[key]=e
        elif e['kind'] in ('content-ready','operation-error','operation-cancel'):
            start=operations.pop(key,None)
            finished.append({'operation':e['operation'],'kind':e['detail']>>32,'path_hash':e['detail']&0xffffffff,
                'ready_sequence':e['sequence'],'outcome':e['kind'],'after_input_ms':relative(e),
                'duration_ms':(e['guest_ns']-start['guest_ns'])/1e6 if start else None})
    for operation in finished:
        frames=[e for e in own if e['kind']=='content-presented' and operation['ready_sequence']<=e['operation']<e['sequence']] if operation['outcome']=='content-ready' else []
        operation['input_to_scanout_ms']=relative(frames[0]) if frames else None
    expected=action.get('semantic_kind')
    matching=[o for o in finished if o['kind']==expected and o['duration_ms'] is not None and o['input_to_scanout_ms'] is not None]
    layout=layout_presented_after(selected,lo,action['semantic_layout']) if action.get('semantic_layout') else None
    return {'valid':True,'view':view,'input_guest_ns':origin,'operations':finished,
        'pending_operations':len(operations),
        'view_create_ms':[relative(e) for e in own if e['kind']=='view-create'],
        'bridge_ready_ms':[relative(e) for e in own if e['kind']=='bridge-ready'],
        'paint_ready_ms':[relative(e) for e in own if e['kind']=='paint-ready'],
        'presented_ms':[relative(e) for e in own if e['kind'] in ('presented','content-presented')],
        'input_to_scanout_ms':relative(layout) if layout else matching[0]['input_to_scanout_ms'] if len(matching)==1 else None,
        'input_to_visible_ms':None}
