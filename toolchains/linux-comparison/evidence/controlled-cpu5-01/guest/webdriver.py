#!/usr/bin/env python3
"""Guest-only genuine WebDriver transport; log responses without altering metrics."""
import argparse,json,pathlib,time,urllib.request
p=argparse.ArgumentParser();p.add_argument('method');p.add_argument('path');p.add_argument('payload',nargs='?');a=p.parse_args()
root=pathlib.Path('/home/aluminos/linux-comparison/runtime/controlled-cpu5-01')
payload=None if a.payload is None else json.loads(a.payload)
request=urllib.request.Request('http://127.0.0.1:8000'+a.path,data=None if payload is None else json.dumps(payload).encode(),method=a.method,headers={'Content-Type':'application/json'})
with urllib.request.urlopen(request,timeout=30) as response:raw=response.read()
value=json.loads(raw)
with (root/'webdriver.jsonl').open('a') as f:f.write(json.dumps({'time_ns':time.time_ns(),'method':a.method,'path':a.path,'payload':payload,'response':value})+'\n')
print(json.dumps(value,ensure_ascii=False))
