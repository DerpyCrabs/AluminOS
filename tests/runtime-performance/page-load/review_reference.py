#!/usr/bin/env python3
"""Accept only exact pixel copies of a manually inspected complete index."""
import argparse, hashlib, json, pathlib, platform
from PIL import Image

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('root',type=pathlib.Path)
p.add_argument('--reference',type=pathlib.Path,required=True)
p.add_argument('--reference-sha256',required=True)
p.add_argument('--platform',choices=['native','linux'],default='native')
a=p.parse_args()
assert platform.node() in ('spark-acb5','spark-a862','spark-13c3'), 'Spark-only evidence processing'
assert hashlib.sha256(a.reference.read_bytes()).hexdigest()==a.reference_sha256
crop=(32,68,992,736) if a.platform=='native' else (31,91,991,759)
expected='1a4e6e7929c72f16d8db487e780bc208453d21e88ba941917bf8c88c464337b2' if a.platform=='native' else '5d83d5defe9bb5ec61c6c036576f76740aff5f1c25230dbd67fafa2aee7ea246'
with Image.open(a.reference) as image:
    assert image.size==(1024,768)
    reference=image.convert('RGB').tobytes()
    assert hashlib.sha256(image.convert('RGB').crop(crop).tobytes()).hexdigest()==expected
count=0
for file in sorted(a.root.glob(f'{a.platform}*-speedometer-*/measurement.json')):
    directory=file.parent;measurement=json.loads(file.read_text());frame=directory/'final.png'
    assert measurement['page']=='speedometer' and measurement['configuration'] in (('native1','native4') if a.platform=='native' else ('linux4',))
    if a.platform=='linux': assert tuple(json.loads((directory/'crop.json').read_text()))==crop
    with Image.open(frame) as image:
        assert image.size==(1024,768)
        assert image.convert('RGB').tobytes()==reference, f'{directory}: changed pixels require manual inspection'
        content=hashlib.sha256(image.convert('RGB').crop(crop).tobytes()).hexdigest()
    assert measurement['content_sha256']==content
    review=dict(status='pass',page='speedometer',sha256=hashlib.sha256(frame.read_bytes()).hexdigest(),
        method='exact full-frame RGB match to manually inspected complete index; includes address bar and chrome',
        reference=str(a.reference),reference_sha256=a.reference_sha256,
        limitation='visual content acceptance only; timing, lifecycle, provenance and profiles verified separately')
    path=directory/'review.json'
    if path.exists():
        prior=json.loads(path.read_text())
        assert prior['status']=='pass' and prior['sha256']==review['sha256'], 'never overwrite a rejected or changed review'
    else: path.write_text(json.dumps(review,indent=2)+'\n')
    count+=1
assert count, 'no completed measurements'
print(f'PASS: {count} {a.platform} full frames exactly match the inspected reference')
