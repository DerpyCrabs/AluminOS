#!/usr/bin/env python3
"""Verify captured Linux4 process, geometry, binary and display evidence."""
import argparse,hashlib,json,pathlib,uuid
from PIL import Image
p=argparse.ArgumentParser();p.add_argument('root',type=pathlib.Path)
p.add_argument('--page',choices=['all','speedometer','google'],default='all');a=p.parse_args();records=[];drivers=set();units=set();boots=set();qemus=set()
assert hashlib.sha256((a.root/'linux-binaries.sha256').read_bytes()).hexdigest()=='8816d6eb9abb98fbf6c166eccd754efb246bf08280f468e0ad455f421f00e4eb'
assert (a.root/'linux-binaries-check.txt').read_text().count(': OK\n')==4
for page in (['speedometer','google'] if a.page=='all' else [a.page]):
 for trial in range(1,11):
  d=a.root/f'linux4-{page}-{trial:02}';m=json.loads((d/'measurement.json').read_text());review=json.loads((d/'review.json').read_text())
  boot=str(uuid.UUID((a.root/f'boot-{d.name}'/'new-boot-id.txt').read_text().strip()))
  assert boot not in boots,'guest reused between cold trials';boots.add(boot)
  affinity=json.loads((d/'affinity.json').read_text());expected=affinity['expected']
  identity=(expected['pid'],expected['starttime']);assert identity not in qemus;qemus.add(identity)
  assert expected['requested']['cpus']==[5,6,7,8] and expected['requested']['io']==9
  assert expected['exe_sha256']=='0b9c361c274b92b8ae3f4183900e7c9cc3a73150415be057bfad57abd1f7e446'
  assert all(mask==expected['after'].get(tid,[9]) for tid,mask in affinity['actual'].items())
  assert not m.get('diagnostic_profile_frequency_hz',0), 'diagnostic software profile is not an acceptance timing'
  assert not m.get('diagnostic_no_preflight_js',False), 'preparation experiment is not an acceptance timing'
  assert review['status']=='pass' and review['sha256']==hashlib.sha256((d/'final.png').read_bytes()).hexdigest()
  state=m['state'];assert [state['width'],state['height'],state['dpr'],state['ready']]==[960,668,1,'complete']
  crop=json.loads((d/'crop.json').read_text());assert crop[2]-crop[0]==960 and crop[3]-crop[1]==668
  with Image.open(d/'final.png') as image:
   assert image.size==(1024,768)
   assert hashlib.sha256(image.convert('RGB').crop(crop).tobytes()).hexdigest()==m['content_sha256']
  launch=json.loads((d/'launch.json').read_text());unit=next(v for v in launch if v.startswith('--unit='));assert unit not in units;units.add(unit)
  assert any(v.endswith(d.name+'/cache') for v in launch) and any(v.endswith(d.name+'/config') for v in launch)
  processes=(d/'processes.txt').read_text();rows=[line.split(None,4) for line in processes.splitlines()]
  for role in ['Ladybird','RequestServer','ImageDecoder','WebContent','WebDriver']:
   matches=[r for r in rows if len(r)==5 and r[3]==role];assert matches,(d,role)
   if role=='WebDriver':
    assert len(matches)==1 and (boot,matches[0][0]) not in drivers,(d,matches);drivers.add((boot,matches[0][0]))
  files=['measurement.json','final.png','review.json','launch.json','processes.txt','geometry.json','crop.json','qmp.jsonl','samples.jsonl']
  records.append({'page':page,'trial':trial,'boot_id':boot,'qemu_identity':identity,'directory':str(d),'hashes':{f:hashlib.sha256((d/f).read_bytes()).hexdigest() for f in files}})
(a.root/'linux-verification.json').write_text(json.dumps({'status':'pass','page_scope':a.page,'fresh_webdriver_processes':len(drivers),'fresh_units':len(units),'fresh_guest_boots':len(boots),'records':records},indent=2)+'\n')
print(f'PASS:{len(records)} Linux4 loads; unique guest boots/browser processes/config/cache; stock service processes; binary hashes; actual960x668 viewport and captured pixels')
