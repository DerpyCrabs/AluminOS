#!/usr/bin/env python3
"""Spark3 native guest QMP evidence, input, and screen capture (no host browser)."""
import argparse,json,pathlib,socket,time
p=argparse.ArgumentParser();p.add_argument('command');p.add_argument('arguments',nargs='?',default='{}');a=p.parse_args()
r=pathlib.Path('/home/crab/Projects/AluminOS-linux-comparison')
log=r/'runtime/qmp.jsonl';log.parent.mkdir(exist_ok=True)
with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as s,log.open('a') as out:
 s.settimeout(15);s.connect(str(r/'run/qmp.sock'));f=s.makefile('rwb',buffering=0)
 def record(direction,value):
  out.write(json.dumps({'time_ns':time.time_ns(),'direction':direction,'message':value})+'\n');out.flush()
 def receive():
  value=json.loads(f.readline());record('receive',value);return value
 assert 'QMP' in receive()
 def execute(name,args,ident):
  value={'execute':name,'arguments':args,'id':ident};record('send',value);f.write((json.dumps(value)+'\n').encode())
  while True:
   result=receive()
   if result.get('id')==ident:
    if 'error' in result:raise RuntimeError(result)
    return result['return']
 execute('qmp_capabilities',{},'capabilities')
 print(json.dumps(execute(a.command,json.loads(a.arguments),'action'),indent=2))
