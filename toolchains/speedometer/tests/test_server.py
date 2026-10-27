"""Run on Spark3 against the real pinned prepared root; no browser claim."""
import hashlib
import http.client
import importlib.util
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import unittest
from urllib.parse import urlsplit

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('speedometer_server', HERE / 'server.py')
server = importlib.util.module_from_spec(spec)
spec.loader.exec_module(server)
ROOT = Path(os.environ['SPEEDOMETER_ROOT'])
FIXTURE = Path(os.environ['HTTPS_FIXTURE'])

class Tests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.root, cls.files = server.authenticate(ROOT)

    def test_actual_tree_all_32_entries_and_javascript_mime(self):
        prepared=json.loads((ROOT.parent/'prepared.json').read_text())
        self.assertEqual(len(prepared['suite_entries']),32)
        root_fd=os.open(self.root,os.O_RDONLY|os.O_DIRECTORY)
        try:
            for entry in prepared['suite_entries']:
                path='/speedometer/resources/'+urlsplit(entry).path
                relative,data,sha=server.read_file(root_fd,self.files,server.relative_path(path))
                self.assertEqual(sha,self.files[relative]); self.assertTrue(data)
                self.assertEqual(server.content_type(relative),'text/html; charset=utf-8')
            scripts=[p for p in self.files if Path(p).suffix in ('.js','.mjs')]
            self.assertTrue(any(p.endswith('.mjs') for p in scripts))
            for path in scripts: self.assertEqual(server.content_type(path),'text/javascript')
            _,actual,_=server.read_file(root_fd,self.files,server.relative_path('/speedometer/?startAutomatically'))
            self.assertEqual(actual,(ROOT/'index.html').read_bytes())
        finally: os.close(root_fd)

    def test_bad_paths_and_symlinks_are_rejected(self):
        for path in ['/etc/passwd','/speedometer/../index.html','/speedometer/%2e%2e/index.html',
                     '/speedometer/a//b','/speedometer/%00','/speedometer/%5csecret',
                     '/speedometer/%xx','https://elsewhere/speedometer/']:
            with self.subTest(path=path),self.assertRaises((ValueError,UnicodeError)):
                server.relative_path(path)
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary); (root/'escape').symlink_to(ROOT/'index.html')
            fd=os.open(root,os.O_RDONLY|os.O_DIRECTORY)
            try:
                with self.assertRaises(OSError): server.read_file(fd,{},['escape'])
            finally: os.close(fd)
            with self.assertRaises((ValueError,FileNotFoundError)): server.authenticate(root)

    def test_real_verified_https_bytes_status_and_evidence(self):
        with tempfile.TemporaryDirectory() as temporary:
            work=Path(temporary); tls=work/'tls'; logs=work/'logs'
            subprocess.run([sys.executable,str(FIXTURE),'prepare',str(tls)],check=True)
            stderr=(work/'server.stderr').open('wb')
            process=subprocess.Popen([sys.executable,str(HERE/'server.py'),str(ROOT),str(tls),str(logs)],stderr=stderr)
            try:
                deadline=time.monotonic()+15
                while not (logs/'ready.json').exists():
                    self.assertIsNone(process.poll(),(work/'server.stderr').read_text())
                    self.assertLess(time.monotonic(),deadline)
                    time.sleep(.05)
                context=ssl.create_default_context(cafile=str(tls/'ca.pem'))
                def get(path,host='aluminos.test'):
                    with socket.create_connection(('127.0.0.1',8443),timeout=5) as raw:
                        with context.wrap_socket(raw,server_hostname='aluminos.test') as secure:
                            secure.sendall(f'GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n'.encode())
                            response=http.client.HTTPResponse(secure); response.begin()
                            return response.status,response.getheader('Content-Type'),response.read()
                for path,relative,mime in [('/speedometer/?startAutomatically','index.html','text/html; charset=utf-8'),
                    ('/speedometer/resources/main.mjs','resources/main.mjs','text/javascript'),
                    ('/speedometer/resources/perf.webkit.org/public/v3/','resources/perf.webkit.org/public/v3/index.html','text/html; charset=utf-8')]:
                    status,actual_mime,body=get(path)
                    self.assertEqual(status,200);self.assertEqual(actual_mime,mime);self.assertEqual(body,(ROOT/relative).read_bytes())
                self.assertEqual(get('/speedometer/','wrong.test')[0],400)
                self.assertEqual(get('/speedometer/%2e%2e/index.html')[0],400)
                self.assertEqual(get('/speedometer/no-such-file')[0],404)
                # Four live TLS clients occupy the bounded worker slots. A
                # fifth is closed rather than creating another handler thread.
                clients=[]
                try:
                    for _ in range(4):
                        raw=socket.create_connection(('127.0.0.1',8443),timeout=5)
                        clients.append(context.wrap_socket(raw,server_hostname='aluminos.test'))
                    with socket.create_connection(('127.0.0.1',8443),timeout=5) as fifth:
                        with self.assertRaises((OSError,ssl.SSLError)):
                            context.wrap_socket(fifth,server_hostname='aluminos.test')
                    # Repeated bytes avoid the inactivity timeout. The total
                    # lifetime watchdog must still end this connection in ~10s.
                    started=time.monotonic(); clients[0].settimeout(.2); closed=False
                    for _ in range(65):
                        try:
                            clients[0].sendall(b'G')
                            if clients[0].recv(1)==b'': closed=True;break
                        except socket.timeout: continue
                        except OSError: closed=True;break
                    self.assertTrue(closed)
                    self.assertLess(time.monotonic()-started,12)
                finally:
                    for client in clients: client.close()
                records=[json.loads(line) for line in (logs/'requests.jsonl').read_text().splitlines() if 'status' in json.loads(line)]
                self.assertEqual(len(records),6)
                for record in records[:3]:
                    self.assertEqual(record['sha256'],self.files[record['path']])
                    self.assertEqual(record['length'],(ROOT/record['path']).stat().st_size)
                # Retain actual positive/negative request evidence, not TLS keys.
                evidence=Path(os.environ['SPEEDOMETER_EVIDENCE']);evidence.mkdir(parents=True,exist_ok=True)
                (evidence/'requests.jsonl').write_text((logs/'requests.jsonl').read_text())
                (evidence/'ready.json').write_text((logs/'ready.json').read_text())
            finally:
                process.terminate()
                try: process.wait(timeout=15)
                except subprocess.TimeoutExpired: process.kill();process.wait();raise
                stderr.close()

if __name__=='__main__':
    if socket.gethostname().split('.')[0]!='spark-acb5':raise SystemExit('Spark3 only')
    unittest.main()
