"""Real authenticated host HTTPS for the browser page, not a browser render test."""
from pathlib import Path
import http.client
import importlib.util
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / 'xtask/https_fixture.py'
spec = importlib.util.spec_from_file_location('fixture', SCRIPT)
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)

class BrowserPage(unittest.TestCase):
    def test_real_https_document_and_existing_nonce_endpoint(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp) / 'https'
            fixture.prepare(directory)
            nonce = (directory / 'https-nonce').read_text()
            with (directory / 'requests.log').open('w+') as log, (directory / 'stderr').open('w+') as errors:
                child = subprocess.Popen([sys.executable, str(SCRIPT), 'serve', str(directory)], stdout=log, stderr=errors)
                try:
                    deadline = time.monotonic() + 5
                    while not (directory / 'ready').exists():
                        self.assertIsNone(child.poll())
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(.01)
                    trusted = ssl.create_default_context(cafile=str(directory / 'ca.pem'))
                    responses = {}
                    for path in ['/browser', '/aluminos']:
                        with socket.create_connection(('127.0.0.1', 8443), timeout=3) as raw:
                            with trusted.wrap_socket(raw, server_hostname='aluminos.test') as tls:
                                tls.sendall(f'GET {path} HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n'.encode())
                                response = http.client.HTTPResponse(tls)
                                response.begin()
                                self.assertEqual(response.version, 11)
                                self.assertEqual(response.status, 200, path)
                                body = response.read()
                                self.assertEqual(int(response.getheader('Content-Length')), len(body))
                                responses[path] = body
                                if path == '/browser':
                                    self.assertEqual(response.getheader('Content-Type'), 'text/html; charset=utf-8')
                    body = responses['/browser'].decode()
                    self.assertIn(f'id="nonce">{nonce}</code>', body)
                    self.assertIn('id="source"', body)
                    self.assertIn('id="destination"', body)
                    self.assertIn('addEventListener', body)
                    self.assertIn("innerWidth === 840 && innerHeight === 568", body)
                    self.assertIn("window.addEventListener('resize', viewportChanged)", body)
                    self.assertIn("source.value === 'café' && destination.value === 'café'", body)
                    self.assertIn("event.data === 'x' && source.value === ''", body)
                    self.assertNotIn('src="http', body)
                    self.assertIn(r"'\nDestination: '", body)
                    self.assertNotIn("'\nDestination: '", body)
                    self.assertEqual(responses['/aluminos'], f'AluminOS HTTPS nonce={nonce}\n'.encode())
                    log.seek(0)
                    self.assertEqual(log.read(), f'GET /browser host=aluminos.test nonce={nonce}\nBROWSER RESPONSE 200 nonce={nonce}\nGET /aluminos host=aluminos.test nonce={nonce}\nRESPONSE 200 nonce={nonce}\n')
                finally:
                    child.terminate()
                    child.wait(timeout=5)

    def test_shell_input_endpoint_is_explicit_browser_only(self):
        for command, port, accepted in [('serve',8443,False),('serve_browser',8443,True),('serve_audio',18443,False)]:
            with self.subTest(command=command), tempfile.TemporaryDirectory() as temp:
                directory=Path(temp)/'https';fixture.prepare(directory)
                nonce=(directory/'https-nonce').read_text()
                with (directory/'requests.log').open('w+') as log, (directory/'stderr').open('w+') as errors:
                    child=subprocess.Popen([sys.executable,str(SCRIPT),command,str(directory)],stdout=log,stderr=errors)
                    try:
                        deadline=time.monotonic()+5
                        while not (directory/'ready').exists():
                            self.assertIsNone(child.poll());self.assertLess(time.monotonic(),deadline);time.sleep(.01)
                        trusted=ssl.create_default_context(cafile=str(directory/'ca.pem'))
                        for path in ['/shell-input','/browser']:
                            with socket.create_connection(('127.0.0.1',port),timeout=3) as raw:
                                with trusted.wrap_socket(raw,server_hostname='aluminos.test') as tls:
                                    tls.sendall(f'GET {path} HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n'.encode())
                                    response=http.client.HTTPResponse(tls);response.begin();body=response.read()
                                    self.assertEqual(response.status,200 if accepted or path=='/browser' else 400)
                                    if path=='/browser':self.assertEqual(body,fixture.browser_page(nonce))
                                    elif accepted:
                                        self.assertEqual(body,fixture.shell_input_page(nonce))
                                        self.assertIn(b"source.setSelectionRange(0, 0, direction)",body)
                                        self.assertIn(b"destination.focus(); source.focus()",body)
                    finally:
                        child.terminate();child.wait(timeout=5)

if __name__ == '__main__':
    unittest.main()
