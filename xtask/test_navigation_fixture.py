#!/usr/bin/env python3
"""Actual TLS navigation fixture protocol; no QEMU or trust-all client."""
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
sys.dont_write_bytecode=True
ROOT=Path(__file__).resolve().parents[1]
SCRIPT=ROOT/'xtask/https_fixture.py'
spec=importlib.util.spec_from_file_location('fixture',SCRIPT)
fixture=importlib.util.module_from_spec(spec);spec.loader.exec_module(fixture)
BASELINE_BROWSER='2f38114d0d1d6de98d2f8c5b9cb2ff3668d1b6863f4f0b92d65fe1c6916defbb'
PROGRAM="import runpy,sys;runpy.run_path(sys.argv[1],run_name='fixture_test')['serve'](sys.argv[2],port=int(sys.argv[3]),shell_input=sys.argv[4]=='1')"

class NavigationFixture(unittest.TestCase):
    def test_mode_isolation_fresh_markers_and_unchanged_browser_bytes(self):
        target=ROOT/'target/navigation-fixture-tests';target.mkdir(parents=True,exist_ok=True)
        for enabled in (False,True):
            with self.subTest(enabled=enabled):
                directory=Path(tempfile.mkdtemp(prefix='tls-',dir=target))/'https'
                fixture.prepare(directory)
                nonce=(directory/'https-nonce').read_text()
                with socket.socket() as available:
                    available.bind(('127.0.0.1',0));port=available.getsockname()[1]
                env=dict(os.environ,PYTHONDONTWRITEBYTECODE='1');env.pop('ALUMINOS_DERP_ORIGIN',None)
                (directory/'invocation.json').write_text(json.dumps({'shell_input':enabled,'port':port}))
                with (directory/'requests.log').open('w+') as log,(directory/'stderr.log').open('w+') as errors:
                    child=subprocess.Popen([sys.executable,'-B','-c',PROGRAM,str(SCRIPT),str(directory),str(port),'1' if enabled else '0'],env=env,stdout=log,stderr=errors)
                    try:
                        until=time.monotonic()+5
                        while not (directory/'ready').exists():
                            self.assertIsNone(child.poll());self.assertLess(time.monotonic(),until);time.sleep(.01)
                        context=ssl.create_default_context(cafile=str(directory/'ca.pem'))
                        def get(path,host='aluminos.test'):
                            with socket.create_connection(('127.0.0.1',port),timeout=3) as raw:
                                with context.wrap_socket(raw,server_hostname='aluminos.test') as tls:
                                    tls.sendall(f'GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n'.encode())
                                    response=http.client.HTTPResponse(tls);response.begin()
                                    return response.status,dict(response.getheaders()),response.read()
                        status,headers,body=get('/browser');self.assertEqual(status,200)
                        self.assertEqual(hashlib.sha256(body.replace(nonce.encode(),b'0'*32)).hexdigest(),BASELINE_BROWSER)
                        if not enabled:
                            self.assertEqual(get('/shell-navigation/a')[0],404)
                            self.assertEqual(get('/shell-navigation/b')[0],404)
                            self.assertEqual(get('/shell-navigation/pending')[0],404)
                            continue
                        with socket.create_connection(('127.0.0.1',port),timeout=3) as raw:
                            with context.wrap_socket(raw,server_hostname='aluminos.test') as tls:
                                tls.sendall(b'GET /shell-navigation/pending HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n')
                                response=http.client.HTTPResponse(tls);response.begin()
                                self.assertEqual(response.status,200)
                                size=int(response.getheader('Content-Length'))
                                self.assertIn(b'Pending navigation',response.read(size-1))
                                tls.settimeout(.05)
                                with self.assertRaises(TimeoutError):response.read(1)
                                response.close()
                        until=time.monotonic()+3
                        while 'NAVIGATION CANCELLED' not in (directory/'requests.log').read_text():
                            self.assertLess(time.monotonic(),until);time.sleep(.01)
                        bodies=[];colors=[]
                        for page,visit in [('a',1),('a',2),('b',3)]:
                            status,headers,body=get('/shell-navigation/'+page)
                            self.assertEqual(status,200);self.assertEqual(headers['Cache-Control'],'no-store')
                            expected,color=fixture.shell_navigation_page(nonce,page,visit)
                            self.assertEqual(body,expected);self.assertIn(('background:rgb(%d,%d,%d)'%color).encode(),body)
                            bodies.append(body);colors.append(color)
                        self.assertEqual(len(set(colors)),3)
                        self.assertNotEqual(bodies[0],bodies[1]);self.assertNotEqual(bodies[1],bodies[2])
                        self.assertEqual(get('/shell-navigation/c')[0],404)
                        self.assertEqual(get('/shell-navigation/a?ignored=1')[0],404)
                        self.assertEqual(get('/shell-navigation/a','wrong.test')[0],400)
                        status,headers,body=get('/browser');self.assertEqual(status,200)
                        self.assertEqual(hashlib.sha256(body.replace(nonce.encode(),b'0'*32)).hexdigest(),BASELINE_BROWSER)
                    finally:
                        child.terminate();child.wait(timeout=5)

if __name__=='__main__':unittest.main()
