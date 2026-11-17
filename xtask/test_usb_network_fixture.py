#!/usr/bin/env python3
"""Authenticated streaming fixture with an explicit fault-injection barrier."""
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
SCRIPT=Path(__file__).with_name('https_fixture.py')
spec=importlib.util.spec_from_file_location('fixture',SCRIPT)
fixture=importlib.util.module_from_spec(spec);spec.loader.exec_module(fixture)
class UsbNetworkFixture(unittest.TestCase):
    def test_stream_stays_incomplete_until_release_and_matches_numbered_payload(self):
        self.check_fixture(False)

    def test_composite_audio_waits_for_authenticated_host_gate(self):
        self.check_fixture(True)

    def check_fixture(self, composite):
        with tempfile.TemporaryDirectory() as temp:
            directory=Path(temp)/"https";fixture.prepare(directory);nonce=(directory/'https-nonce').read_text()
            with (directory/'log').open('w') as log:
                child=subprocess.Popen([sys.executable,str(SCRIPT),'serve_browser',str(directory)],env=dict(os.environ,ALUMINOS_USB_NETWORK='1',ALUMINOS_USB_AUDIO='0' if composite else '1',ALUMINOS_USB_COMPOSITE='audio-storage' if composite else '0'),stdout=log,stderr=log)
                try:
                    def wait(path):
                        until=time.monotonic()+5
                        while not path.exists():
                            self.assertIsNone(child.poll());self.assertLess(time.monotonic(),until);time.sleep(.01)
                    wait(directory/'ready')
                    context=ssl.create_default_context(cafile=str(directory/'ca.pem'))
                    def get(path):
                        with socket.create_connection(('127.0.0.1',8443),timeout=5) as raw,context.wrap_socket(raw,server_hostname='aluminos.test') as tls:
                            tls.sendall(f'GET {path} HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n'.encode())
                            response=http.client.HTTPResponse(tls);response.begin();return response.status,response.read()
                    for value in ('usb','ab'):
                        self.assertEqual(get('/system-runner-text?nonce='+nonce+'&value='+value),(200,b'accepted'))
                        self.assertEqual(json.loads((directory/'system-runner-text.json').read_text()),{'nonce':nonce,'value':value})
                    for query in ('nonce='+'0'*32+'&value=ab','nonce='+nonce+'&value=wrong','nonce='+nonce+'&value=ab&extra=1'):
                        self.assertEqual(get('/system-runner-text?'+query)[0],400)
                    self.assertEqual(json.loads((directory/'system-runner-text.json').read_text())['value'],'ab')
                    self.assertEqual(get('/usb-audio-next?nonce='+nonce),(200,b'0' if composite else b'1'))
                    self.assertEqual(get('/usb-audio-next?nonce='+'0'*32)[0],400)
                    (directory/'usb-audio-next.json').write_text(json.dumps({'nonce':'0'*32,'cycle':3}))
                    self.assertEqual(get('/usb-audio-next?nonce='+nonce),(200,b'0' if composite else b'1'))
                    (directory/'usb-audio-next.json').write_text(json.dumps({'nonce':nonce,'cycle':2}))
                    self.assertEqual(get('/usb-audio-next?nonce='+nonce),(200,b'2'))
                    self.assertEqual(get('/usb-audio-result?nonce='+nonce+'&cycle=4&ok=1')[0],400)
                    for cycle in (1,2,3):
                        self.assertEqual(get(f'/usb-audio-result?nonce={nonce}&cycle={cycle}&ok=1'),(200,b''))
                        self.assertEqual(json.loads((directory/f'usb-audio-result-{cycle}.json').read_text()),{'nonce':nonce,'cycle':cycle,'ended':True})
                    with socket.create_connection(('127.0.0.1',8443),timeout=5) as raw,context.wrap_socket(raw,server_hostname='aluminos.test') as tls:
                        tls.sendall(f'GET /usb-network-stream?nonce={nonce} HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n'.encode())
                        response=http.client.HTTPResponse(tls);response.begin();self.assertEqual(response.status,200)
                        prefix=response.read(4096);expected=fixture.usb_network_payload(nonce)
                        self.assertEqual(len(expected),2621440);self.assertEqual(prefix,expected[:4096]);self.assertEqual(response.length,len(expected)-4096)
                        wait(directory/'usb-network-started.json');self.assertEqual(json.loads((directory/'usb-network-started.json').read_text()),dict(nonce=nonce,bytes=len(expected),prefix=4096))
                        self.assertFalse((directory/'usb-network-complete.json').exists())
                        (directory/'usb-network-release').write_text(nonce)
                        self.assertEqual(prefix+response.read(),expected)
                    with socket.create_connection(('127.0.0.1',8443),timeout=5) as raw,context.wrap_socket(raw,server_hostname='aluminos.test') as tls:
                        tls.sendall(f'GET /usb-network-complete?nonce={nonce}&ok=1 HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n'.encode())
                        response=http.client.HTTPResponse(tls);response.begin();self.assertEqual(response.status,200);response.read()
                        self.assertEqual(json.loads((directory/'usb-network-complete.json').read_text()),dict(nonce=nonce,verified=True,bytes=2621440))
                finally:child.terminate();child.wait(timeout=5)
    def test_nonce_and_script_exact_comparison(self):
        with self.assertRaises(ValueError):fixture.usb_network_payload("';bad")
        script=fixture.usb_network_script('a'*32)
        self.assertIn(b'text===expected',script);self.assertIn(b"+'\\n'",script)
        self.assertIn(b'65536',script)
if __name__=='__main__':unittest.main()
