#!/usr/bin/env python3
"""Require ten visually accepted trials per cell, retaining every rejected attempt."""
import argparse, hashlib, json, math, pathlib, statistics
from visual_timing import PROTOCOL
p=argparse.ArgumentParser();p.add_argument('root',type=pathlib.Path);p.add_argument('--output',type=pathlib.Path,required=True)
p.add_argument('--timing-protocol',choices=[PROTOCOL,'legacy'],default=PROTOCOL)
p.add_argument('--page',choices=['all','speedometer','google'],default='all');a=p.parse_args()
rows=[]
for page in (['speedometer','google'] if a.page=='all' else [a.page]):
    for configuration in ['native1','native4','linux4']:
        measurements=[];rejected=[];ids=set()
        for file in sorted(a.root.glob(f'{configuration}-{page}-*/measurement.json')):
            directory=file.parent;data=json.loads(file.read_text());review=json.loads((directory/'review.json').read_text())
            assert review['page']==page and review['status'] in ['pass','reject']
            assert review['sha256']==hashlib.sha256((directory/'final.png').read_bytes()).hexdigest()
            assert [data['configuration'],data['page']]==[configuration,page]
            assert data.get('timing_protocol','legacy') == a.timing_protocol, 'do not mix timing protocols'
            if a.timing_protocol == PROTOCOL:
                assert not data.get('diagnostic_no_profile',False)
                assert not data.get('diagnostic_host_recording',False)
                assert not data.get('diagnostic_preallocated_ram',False)
                assert not data.get('diagnostic_profile_frequency_hz',0)
                assert not data.get('diagnostic_no_preflight_js',False)
                if configuration.startswith('native'): assert data['profile_frequency_hz']==99
                assert 0 <= data['duration_lower_ms'] <= data['duration_ms'] == data['duration_upper_ms']
            assert data['trial'] not in ids;ids.add(data['trial'])
            assert data['stability_ns']>=2_000_000_000 and 0<data['duration_ms']<120_000
            if review['status']=='pass':measurements.append(data)
            else:rejected.append({'measurement':data,'review':review})
        assert len(measurements)==10,(configuration,page,len(measurements),len(rejected))
        values=sorted(d['duration_ms'] for d in measurements)
        rows.append({'page':page,'configuration':configuration,'trials':10,'attempts':len(ids),'rejected':rejected,
            'median_ms':statistics.median(values),'p90_ms':values[math.ceil(.9*len(values))-1],
            'min_ms':values[0],'max_ms':values[-1],'measurements':measurements})
        if a.timing_protocol == PROTOCOL:
            for bound in ['lower','upper']:
                bounds=sorted(d[f'duration_{bound}_ms'] for d in measurements)
                rows[-1][f'median_{bound}_ms']=statistics.median(bounds)
                rows[-1][f'p90_{bound}_ms']=bounds[8]
a.output.write_text(json.dumps({'endpoint':'last changed displayed frame before 2s visual stability',
    'timing_protocol':a.timing_protocol,
    'page_scope':a.page,
    'p90_method':'nearest rank (n=10: ninth sorted observation)',
    'population':'Ten visually accepted loads per cell; all rejected attempts retained and reported. Timings are conditional on a successful visible load.',
    'rows':rows},indent=2)+'\n')
for row in rows: print(f"{row['page']:12} {row['configuration']:7} median={row['median_ms']:.2f}ms p90={row['p90_ms']:.2f}ms accepted=10/{row['attempts']}")
