#!/usr/bin/env python3
"""Real TLS client tests: no guest, QEMU or trust-all context."""
import http.client
import importlib.util
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import unittest

SCRIPT = Path(__file__).with_name('https_fixture.py')
spec = importlib.util.spec_from_file_location('fixture', SCRIPT)
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)

class HttpsFixture(unittest.TestCase):
    def test_authenticated_request_identity_and_busy_port(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp) / 'https'
            fixture.prepare(directory)
            nonce = (directory / 'https-nonce').read_text()
            self.assertRegex(nonce, r'^[0-9a-f]{32}$')
            self.assertLessEqual((directory / 'https-root.der').stat().st_size, 16384)
            with (directory / 'requests.log').open('w+') as log, (directory / 'stderr').open('w+') as errors:
                child = subprocess.Popen([sys.executable, str(SCRIPT), 'serve', str(directory)], stdout=log, stderr=errors)
                try:
                    deadline = time.monotonic() + 5
                    while not (directory / 'ready').exists():
                        self.assertIsNone(child.poll())
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(.01)
                    # A competing fixture must fail without claiming readiness.
                    second = Path(temp) / 'second'
                    fixture.prepare(second)
                    busy = subprocess.run([sys.executable, str(SCRIPT), 'serve', str(second)], capture_output=True, timeout=5)
                    self.assertNotEqual(busy.returncode, 0)
                    self.assertFalse((second / 'ready').exists())
                    trusted = ssl.create_default_context(cafile=str(directory / 'ca.pem'))
                    for context, hostname in [(ssl.create_default_context(), 'aluminos.test'), (trusted, 'wrong.test')]:
                        with socket.create_connection(('127.0.0.1', 8443), timeout=3) as raw:
                            with self.assertRaises(ssl.SSLCertVerificationError):
                                context.wrap_socket(raw, server_hostname=hostname)
                    with socket.create_connection(('127.0.0.1', 8443), timeout=3) as raw:
                        with trusted.wrap_socket(raw, server_hostname='aluminos.test') as tls:
                            tls.sendall(b'GET /aluminos HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n')
                            response = http.client.HTTPResponse(tls)
                            response.begin()
                            self.assertEqual(response.version, 11)
                            self.assertEqual(response.status, 200)
                            self.assertEqual(response.read(), f'AluminOS HTTPS nonce={nonce}\n'.encode())
                    log.seek(0)
                    self.assertEqual(log.read(), f'GET /aluminos host=aluminos.test nonce={nonce}\nRESPONSE 200 nonce={nonce}\n')
                finally:
                    child.terminate()
                    child.wait(timeout=5)
                self.assertIsNotNone(child.poll())
                # Restart immediately after a real response (server-side
                # TIME_WAIT). This is the host-check -> guest-fixture path.
                (directory / 'ready').unlink()
                restarted = subprocess.Popen([sys.executable, str(SCRIPT), 'serve', str(directory)], stdout=log, stderr=errors)
                try:
                    deadline = time.monotonic() + 5
                    while not (directory / 'ready').exists():
                        self.assertIsNone(restarted.poll())
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(.01)
                finally:
                    restarted.terminate()
                    restarted.wait(timeout=5)

if __name__ == '__main__':
    unittest.main()
