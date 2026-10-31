#!/usr/bin/env python3
import concurrent.futures,hashlib,http.server,importlib.util,json,sys,tempfile,threading,time,unittest,urllib.request
sys.dont_write_bytecode=True
from pathlib import Path
s=importlib.util.spec_from_file_location('gate',Path(__file__).with_name('transfer_gate.py'));gate=importlib.util.module_from_spec(s);s.loader.exec_module(gate)
BODY=b'{"status":"failed","errors":[{"path":"Source","message":"Permission denied"}]}'
class Upstream(http.server.BaseHTTPRequestHandler):
 def log_message(self,*args):pass
 def do_GET(self):
  body=BODY if self.path.startswith('/api/file-jobs/') else b'ordinary app progress'
  self.send_response(200);self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
class ResponseGate(unittest.TestCase):
 def test_only_first_job_response_waits_and_exact_genuine_bytes_resume(self):
  with tempfile.TemporaryDirectory() as directory:
   out=Path(directory);upstream=http.server.ThreadingHTTPServer(('127.0.0.1',0),Upstream);proxy=gate.GateServer(('127.0.0.1',0),upstream.server_port,out,timeout=2)
   for server in (upstream,proxy):threading.Thread(target=server.serve_forever,daemon=True).start()
   def get(path):
    with urllib.request.urlopen(f'http://127.0.0.1:{proxy.server_port}'+path,timeout=3) as response:return response.read()
   try:
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
     pending=pool.submit(get,'/api/file-jobs/real-id')
     deadline=time.monotonic()+2
     while not (out/'held.json').exists():
      self.assertLess(time.monotonic(),deadline);time.sleep(.01)
     with self.assertRaises(concurrent.futures.TimeoutError):pending.result(timeout=.15)
     same=pool.submit(get,'/api/file-jobs/real-id')
     with self.assertRaises(concurrent.futures.TimeoutError):same.result(timeout=.15)
     self.assertEqual(get('/api/files'),b'ordinary app progress')
     record=json.loads((out/'held.json').read_text());self.assertEqual(record['sha256'],hashlib.sha256(BODY).hexdigest())
     (out/'release').write_text('native close admitted\n');self.assertEqual(pending.result(),BODY);self.assertEqual(same.result(),BODY)
     self.assertEqual(get('/api/file-jobs/next'),BODY);self.assertEqual((out/'held-body.json').read_bytes(),BODY)
   finally:
    for server in (proxy,upstream):server.shutdown();server.server_close()
 def test_exact_job_route_and_complete_identifier(self):
  self.assertTrue(gate.JOB.fullmatch('/api/file-jobs/a-b'))
  for path in ('/api/file-jobs','/api/file-jobs/a/resolve','/api/file-jobs/a?x=1','/api/file-jobs/'):
   self.assertIsNone(gate.JOB.fullmatch(path))
if __name__=='__main__':unittest.main()
