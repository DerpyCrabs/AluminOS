#!/usr/bin/env python3
"""Spark3: close setup traffic and start an independently logged benchmark fixture."""
import json,os,pathlib,signal,subprocess,time
r=pathlib.Path('/home/crab/Projects/AluminOS-linux-comparison/runtime')
pid=int((r/'server.pid').read_text())
cmd=pathlib.Path(f'/proc/{pid}/cmdline').read_bytes()
assert str(r/'server.py').encode() in cmd.split(b'\0'), 'refuse unrelated PID'
os.kill(pid,signal.SIGTERM)
for _ in range(20):
 try:
  with __import__('socket').socket() as s:s.bind(('127.0.0.1',8443))
 except OSError:time.sleep(0.1)
 else:break
else:raise RuntimeError('setup server port did not close')
logs=r/'benchmark-server-logs';logs.mkdir(exist_ok=False)
config=json.loads((r/'fixture.json').read_text())
with (r/'benchmark-server-console.log').open('w') as f:
 p=subprocess.Popen(['python3',str(r/'server.py'),config['assets'],str(r/'https'),str(logs)],stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
(r/'benchmark-server.pid').write_text(str(p.pid)+'\n')
print(p.pid)
