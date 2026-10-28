#!/usr/bin/env python3
"""Guest: read completed official data once; retain original browser JSON string."""
import hashlib,json,pathlib,sys,urllib.request
r=pathlib.Path('/home/aluminos/linux-comparison/runtime/controlled-cpu5-01')
session=sys.argv[1]
assert session and '/' not in session
script=(r/'collect-result.js').read_text()
req=urllib.request.Request(f'http://127.0.0.1:8000/session/{session}/execute/sync',data=json.dumps({'script':script,'args':[]}).encode(),headers={'Content-Type':'application/json'})
with urllib.request.urlopen(req,timeout=30) as response:raw=response.read()
(r/'completed-result-webdriver-response.json').write_bytes(raw)
original=json.loads(raw)['value']
assert isinstance(original,str),'official benchmark is not complete'
data=json.loads(original)
assert data['version']=='2.0' and data['url']=='https://aluminos.test/speedometer/'
assert data['observations']['viewportWidth']==960 and data['observations']['viewportHeight']==668
assert data['observations']['devicePixelRatio']==1
assert len(data['measuredValues'])==10
assert all(len(v['tests'])==16 for v in data['measuredValues'])
blob=original.encode('utf-8')
(r/'speedometer-result.json').write_bytes(blob)
(r/'speedometer-result.sha256').write_text(hashlib.sha256(blob).hexdigest()+'  speedometer-result.json\n')
print(data['resultNumber'],data['observations'])
