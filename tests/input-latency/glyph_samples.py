#!/usr/bin/env python3
"""Separate, conservative single-publication glyph proxy; no latency budget.

Requires a verified blank baseline and complete fixed-position 'a' raster.
All overlapping publications count, including partial and unfavorable updates.
This neither changes nor qualifies the existing DOM-marker endpoint. Runtime,
font/fixture pins and prospective collection provenance remain separate checks.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import zlib
from trace_samples import parse_trace

ENDPOINT='QEMU single-publication glyph proxy'
PROFILE='native-aarch64-fixed-a-v1'
REQUIRED=200
FIXTURE=Path(__file__).with_name('fixtures')/'native-first-a.json'
FIELD=[33,116,798,177]


def load_fixture(path=FIXTURE):
    path=Path(path);meta=json.loads(path.read_text())
    if (meta.get('id'),meta.get('glyph'),meta.get('format'),meta.get('surface'),meta.get('region'))!=(
            PROFILE,'a','RGB8',[1024,768],[35,123,14,15]):raise ValueError('unsupported glyph raster profile')
    if meta.get('field_interior')!=FIELD or meta.get('optional_carets')!={'blank':[34,117,1,28],'glyph':[49,117,1,28]}:
        raise ValueError('unsupported text field raster profile')
    packed=path.with_name('native-first-a.rgb.zlib').read_bytes()
    if hashlib.sha256(packed).hexdigest()!=meta['fixture_sha256']:raise ValueError('glyph fixture bytes changed')
    pixels=zlib.decompress(packed)
    if len(pixels)!=630 or meta['raw_bytes']!=630 or hashlib.sha256(pixels).hexdigest()!=meta['crop_sha256']:
        raise ValueError('glyph fixture content changed')
    if hashlib.sha256(bytes([255])*630).hexdigest()!=meta['blank_sha256']:raise ValueError('blank fixture changed')
    return dict(meta,pixels=pixels)


def patch(image,fixture):
    if list(image.size)!=fixture['surface']:raise ValueError('wrong glyph capture geometry')
    x,y,w,h=fixture['region']
    return image.convert('RGB').crop((x,y,x+w,y+h)).tobytes()


def field_matches(image,fixture,has_glyph):
    """Require an empty field or exactly one a, ignoring only its optional caret."""
    if list(image.size)!=fixture['surface']:raise ValueError('wrong glyph capture geometry')
    x,y,w,h=FIELD;actual=bytearray(image.convert('RGB').crop((x,y,x+w,y+h)).tobytes())
    expected=bytearray([255])*len(actual);caret_x=49 if has_glyph else 34
    for caret_y in range(117,145):
        start=((caret_y-y)*w+caret_x-x)*3
        if actual[start:start+3] not in (b'\0\0\0',b'\xff\xff\xff'):return False
        actual[start:start+3]=b'\xff\xff\xff'
    if has_glyph:
        gx,gy,gw,gh=fixture['region']
        for row in range(gh):
            start=((gy-y+row)*w+gx-x)*3
            expected[start:start+gw*3]=fixture['pixels'][row*gw*3:(row+1)*gw*3]
    return actual==expected


def decode(root,record):
    from PIL import Image
    root=Path(root).resolve();source=root/record['capture'];path=source.resolve()
    if not path.is_relative_to(root) or source.is_symlink():raise ValueError('capture escapes owned artifact directory')
    data=path.read_bytes()
    if hashlib.sha256(data).hexdigest()!=record['capture_sha256']:raise ValueError('capture hash mismatch')
    with Image.open(path) as image:return image.convert('RGB')


def overlap(a,b):
    x,y,w,h=a;bx,by,bw,bh=b
    return w>0 and h>0 and x<bx+bw and bx<x+w and y<by+bh and by<y+h


def contains(a,b):
    x,y,w,h=a;bx,by,bw,bh=b
    return x<=bx and y<=by and bx+bw<=x+w and by+bh<=y+h


def bounds(record,count):
    begin,end=record['capture_trace_begin'],record['capture_trace_end']
    if type(begin) is not int or type(end) is not int or not 0<=begin<=end<=count:
        raise ValueError('invalid glyph capture trace bounds')
    return begin,end


def correlate(records,trial,baseline,image,fixture):
    if trial.get('endpoint')!=ENDPOINT or trial.get('glyph_profile')!=PROFILE or trial.get('kind')!='key':
        raise ValueError('explicit separate glyph endpoint/profile required')
    inputs=[row for row in records if row.get('input_index')==trial['input_index']]
    if len(inputs)!=1:raise ValueError('missing/nonunique glyph input')
    injected=inputs[0];before_begin,before_end=bounds(trial['baseline'],len(records));begin,end=bounds(trial,len(records))
    if not before_end<injected['line']<=begin:raise ValueError('blank baseline must complete before measured input')
    flushes=[row for row in records if row['event']=='virtio_gpu_cmd_res_flush' and before_begin<row['line']<=end]
    candidates=[row for row in flushes if injected['line']<row['line'] and overlap(row['rect'],fixture['region'])]
    result=dict(kind='key',input_index=trial['input_index'],accepted=False,
        all_flush_lines=[row['line'] for row in flushes],candidate_lines=[row['line'] for row in candidates])
    def reject(reason):return dict(result,rejection=reason)
    events=injected['arguments'].get('events',[])
    if events!=[{'type':'key','data':{'down':True,'key':{'type':'qcode','data':'a'}}}] or events[0]['data']['down'] is not True:
        return reject('not one physical a press')
    if not field_matches(baseline,fixture,False):return reject('baseline text field is not empty')
    if not field_matches(image,fixture,True):return reject('captured field is not exactly the complete expected a glyph')
    if any(row['event']=='qmp_enter_input_send_event' and before_begin<row['line']<=end
            and row['line']!=injected['line'] for row in records):return reject('overlapping/reset input in proof window')
    if any(row['line']<injected['line'] and overlap(row['rect'],FIELD) for row in flushes):
        return reject('blank baseline raced or became stale before input')
    if len(candidates)!=1:return reject('missing or ambiguous glyph publication')
    flush=candidates[0]
    if not contains(flush['rect'],fixture['region']):return reject('partial glyph publication')
    if flush['line']>begin:return reject('glyph publication during capture')
    return dict(result,accepted=True,glyph_flush_host_us=flush['host_us'],
        glyph_proxy_us=flush['host_us']-injected['host_us'],resource=flush['resource'],rect=flush['rect'])


def summary(samples):
    values=sorted(row['glyph_proxy_us'] for row in samples if row['accepted'])
    result=dict(attempted=len(samples),accepted=len(values),rejected=len(samples)-len(values),
        complete=len(samples)==REQUIRED and len(values)==REQUIRED)
    # Never present a favorable accepted-only percentile for an incomplete set.
    if result['complete']:
        result.update(p50_proxy_us=values[math.ceil(.50*len(values))-1],p99_proxy_us=values[math.ceil(.99*len(values))-1])
    return result


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('trace','trials','output'):parser.add_argument(name,type=Path)
    args=parser.parse_args()
    if args.output.exists():parser.error('output must be new')
    fixture=load_fixture();records=parse_trace(args.trace.read_text());samples=[];seen=set()
    for index,line in enumerate(args.trials.read_text().splitlines()):
        try:
            trial=json.loads(line)
            if trial['input_index'] in seen:raise ValueError('duplicate measured input')
            seen.add(trial['input_index'])
            baseline=decode(args.trials.parent,trial['baseline']);image=decode(args.trials.parent,trial)
            row=correlate(records,trial,baseline,image,fixture)
        except (KeyError,OSError,TypeError,ValueError) as error:
            row=dict(accepted=False,rejection=f'{type(error).__name__}: {error}')
        samples.append(dict(row,trial_index=index))
    result=dict(endpoint=ENDPOINT,glyph_profile=PROFILE,clock='host gettimeofday, microseconds',
        samples=samples,summary=summary(samples),
        inputs={'trace':str(args.trace),'trace_sha256':hashlib.sha256(args.trace.read_bytes()).hexdigest(),
            'trials':str(args.trials),'trials_sha256':hashlib.sha256(args.trials.read_bytes()).hexdigest(),
            'glyph_fixture_sha256':fixture['fixture_sha256']},
        scope='Separate glyph-proxy evidence only; no original marker, first-photon or latency-budget qualification',
        source_and_pin_equivalence='requires independent authenticated prospective collection receipts')
    args.output.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result['summary'],indent=2))
    return 0 if result['summary']['complete'] else 1


if __name__=='__main__':raise SystemExit(main())
