#!/usr/bin/env python3
"""Owned host fixture: hold one genuine job response family, never native service RPC."""
import argparse,hashlib,http.client,http.server,json,re,socket,threading,time
from pathlib import Path
JOB=re.compile(r'/api/file-jobs/[^/?]+\Z')
class GateServer(http.server.ThreadingHTTPServer):
 daemon_threads=True
 def __init__(self,address,upstream,output,timeout=20):
  self.upstream=upstream;self.output=Path(output);self.timeout=timeout
  self.slots=threading.BoundedSemaphore(32);self.gate_lock=threading.Lock();self.claimed=None;self.records=0;self.posts=0
  super().__init__(address,Handler)
 def process_request(self,request,address):
  if not self.slots.acquire(False):
   request.sendall(b'HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n');self.shutdown_request(request);return
  try:super().process_request(request,address)
  except BaseException:self.slots.release();raise
 def process_request_thread(self,request,address):
  try:super().process_request_thread(request,address)
  finally:self.slots.release()
 def hold(self,path,status,body):
  with self.gate_lock:
   if self.claimed is None:self.claimed=path
   if self.claimed!=path:return True
   if self.records>=32:
    (self.output/'overflow').write_text('too many same-job polls\n');return False
   self.records+=1;sequence=self.records
  record={'path':path,'status':status,'size':len(body),'sha256':hashlib.sha256(body).hexdigest(),'sequence':sequence,'policy':'actual backend body retained, headers/body withheld until owned release file'}
  (self.output/f'held-{sequence:03}.body').write_bytes(body)
  (self.output/f'held-{sequence:03}.json').write_text(json.dumps(record,indent=2)+'\n')
  if sequence==1:
   (self.output/'held-body.json').write_bytes(body);(self.output/'held.json').write_text(json.dumps(record,indent=2)+'\n')
  print('GATE held '+json.dumps(record),flush=True)
  deadline=time.monotonic()+self.timeout
  while not (self.output/'release').is_file():
   if time.monotonic()>deadline:
    (self.output/'timed-out').write_text('release absent\n');return False
   time.sleep(.01) # HOST fixture wait; no guest timer/checkpoint/heartbeat.
  (self.output/f'released-{sequence:03}.json').write_text(json.dumps(record,indent=2)+'\n');return True
class Handler(http.server.BaseHTTPRequestHandler):
 protocol_version='HTTP/1.1'
 def log_message(self,*args):pass
 def proxy(self):
  connection=http.client.HTTPConnection('127.0.0.1',self.server.upstream,timeout=30)
  try:
   lengths=self.headers.get_all('Content-Length',[])
   if len(lengths)>1 or (lengths and not lengths[0].isdigit()):self.send_error(400);return
   length=int(lengths[0]) if lengths else 0
   if length>16*1024*1024:self.send_error(413);return
   body=self.rfile.read(length) if length else None
   if self.command=='POST' and self.path=='/api/file-jobs':
    with self.server.gate_lock:
     self.server.posts+=1;sequence=self.server.posts
    if sequence>32:
     (self.server.output/'overflow').write_text('too many job posts\n');self.send_error(503);return
    (self.server.output/f'post-{sequence:03}.body').write_bytes(body or b'')
   headers={k:v for k,v in self.headers.items() if k.lower() not in ('host','connection','accept-encoding','content-length')}
   connection.request(self.command,self.path,body=body,headers=headers);response=connection.getresponse()
   held=None
   if self.command=='GET' and JOB.fullmatch(self.path):
    held=response.read(65537)
    if len(held)>65536:self.send_error(502);return
    if not self.server.hold(self.path,response.status,held):self.send_error(504);return
   self.send_response(response.status)
   for key,value in response.getheaders():
    if key.lower() not in ('connection','transfer-encoding','content-length'):self.send_header(key,value)
   chunked=held is None and response.length is None
   if chunked:self.send_header('Transfer-Encoding','chunked')
   else:self.send_header('Content-Length',str(len(held) if held is not None else response.length))
   self.send_header('Connection','close');self.end_headers()
   if held is not None:self.wfile.write(held);self.wfile.flush()
   else:
    while data:=response.read1(16384):
     if chunked:self.wfile.write(f'{len(data):X}\r\n'.encode())
     self.wfile.write(data)
     if chunked:self.wfile.write(b'\r\n')
     self.wfile.flush()
    if chunked:self.wfile.write(b'0\r\n\r\n');self.wfile.flush()
   print(f'PROXY {self.command} {self.path} status={response.status}',flush=True)
  except (BrokenPipeError,ConnectionResetError,socket.timeout,OSError) as error:
   print(f'PROXY error {self.command} {self.path} {type(error).__name__}',flush=True)
   self.close_connection=True
  finally:connection.close();self.close_connection=True
 do_GET=proxy
 do_POST=proxy
 do_DELETE=proxy
if __name__=='__main__':
 p=argparse.ArgumentParser();p.add_argument('output',type=Path);p.add_argument('--port',type=int,required=True);p.add_argument('--upstream',type=int,required=True);a=p.parse_args()
 root=Path(__file__).resolve().parents[3];out=a.output.resolve()
 if not out.is_relative_to(root/'artifacts') or not all(1024<=port<=65535 for port in (a.port,a.upstream)) or a.port==a.upstream:raise ValueError('new owned artifacts fixture and distinct unprivileged ports required')
 out.mkdir(parents=True,exist_ok=False)
 server=GateServer(('127.0.0.1',a.port),a.upstream,out)
 (out/'ready').write_text(str(server.server_port)+'\n');server.serve_forever()
