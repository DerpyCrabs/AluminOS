"""Real HTTP/TLS tests for the host gateway; no guest or application server starts."""
import contextlib
import http.client
import http.server
import importlib.util
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

sys.dont_write_bytecode = True
SCRIPT = Path(__file__).with_name('https_fixture.py')
spec = importlib.util.spec_from_file_location('fixture', SCRIPT)
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)
ROOT = SCRIPT.parent.parent


class Origin(unittest.TestCase):
    def test_network_origins_and_default(self):
        self.assertEqual(fixture.DEFAULT_APP_SERVER, 'http://127.0.0.1:3001')
        for value, expected in [
            ('http://127.0.0.1:3001', 'http://127.0.0.1:3001'),
            ('https://Media.Example:8443/', 'https://media.example:8443'),
            ('http://localhost', 'http://localhost'),
            ('https://[::1]:443', 'https://[::1]:443'),
        ]:
            self.assertEqual(fixture.app_server_origin(value), expected)
        for value in ['', 'ftp://host:3001', 'http://host:0', 'http://host:65536',
                      'http://host:', 'http://host:wat', 'http://user@host:3001',
                      'https://user:password@host', 'http://host/path', 'http://host?x=1',
                      'http://host?', 'http://host#', 'http://host#fragment',
                      'http://bad_host:3001', 'http://host\n:3001', ' http://host',
                      'http://host\\other', 'http://[broken]:3001']:
            with self.subTest(value=value), self.assertRaises(ValueError):
                fixture.app_server_origin(value)

    def test_legacy_media_origin_stays_pinned(self):
        self.assertEqual(fixture.desktop_media_origin('http://127.0.0.1:31983'),
                         'http://127.0.0.1:31983')
        for origin in ['http://127.0.0.1:3001', 'https://127.0.0.1:31983',
                       'http://localhost:31983', 'http://remote.example:31983']:
            with self.assertRaises(ValueError):
                fixture.desktop_media_origin(origin)

    def test_client_mode_defaults_without_changing_fixture_modes(self):
        with mock.patch.dict(os.environ, {}, clear=True), mock.patch.object(fixture, 'serve') as serve:
            fixture.serve_desktop_client('/prepared/tls')
            serve.assert_called_once_with('/prepared/tls', handshake_timeout=30, port=18444,
                                          app_server='http://127.0.0.1:3001')
        with mock.patch.dict(os.environ, {'ALUMINOS_APP_SERVER': 'https://media.example:8443'}, clear=True), mock.patch.object(fixture, 'serve') as serve:
            fixture.serve_desktop_client('/prepared/tls')
            self.assertEqual(serve.call_args.kwargs['app_server'], 'https://media.example:8443')


class Backend(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path == '/stream':
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Transfer-Encoding', 'chunked')
            self.end_headers()
            self.wfile.write(b'8\r\ndata: x\n\r\n')
            self.wfile.flush()
            self.server.stream_release.wait(5)
            self.wfile.write(b'0\r\n\r\n')
            return
        payload = json.dumps({'path': self.path, 'host': self.headers['Host'],
                              'cookie': self.headers.get('Cookie'),
                              'range': self.headers.get('Range')}).encode()
        self.send_response(206 if self.headers.get('Range') else 200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(payload)))
        self.send_header('Set-Cookie', 'session=real-server; HttpOnly')
        self.end_headers()
        self.wfile.write(payload)

    def do_POST(self):
        payload = self.rfile.read(int(self.headers['Content-Length']))
        self.send_response(201)
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


class Gateway(unittest.TestCase):
    def setUp(self):
        (ROOT / 'target').mkdir(exist_ok=True)
        self.directory = Path(tempfile.mkdtemp(dir=ROOT / 'target', prefix='desktop-gateway-'))
        self.tls = self.directory / 'gateway'
        fixture.prepare(self.tls)

    @contextlib.contextmanager
    def upstream(self, tls=False):
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Backend)
        server.daemon_threads = True
        server.stream_release = threading.Event()
        if tls:
            key, certificate = self.directory / 'origin.key', self.directory / 'origin.pem'
            subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt',
                            'ec_paramgen_curve:prime256v1', '-nodes', '-days', '1',
                            '-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost',
                            '-keyout', str(key), '-out', str(certificate)], check=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=20)
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(certificate, key)
            server.socket = context.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_port
        finally:
            server.stream_release.set()
            server.shutdown()
            server.server_close()
            thread.join(5)

    @contextlib.contextmanager
    def gateway(self, origin, trust=None, legacy=False):
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
        environment = dict(os.environ, ALUMINOS_APP_SERVER=origin,
                           ALUMINOS_DERP_ORIGIN='http://127.0.0.1:1',
                           PYTHONDONTWRITEBYTECODE='1')
        if legacy:
            environment['ALUMINOS_DERP_ORIGIN'] = origin
            environment['ALUMINOS_APP_SERVER'] = 'https://unused.example'
        environment.pop('SSL_CERT_FILE', None)
        environment.pop('SSL_CERT_DIR', None)
        if trust:
            environment['SSL_CERT_FILE'] = str(trust)
        (self.tls / 'ready').unlink(missing_ok=True)
        mode = 'serve' if legacy else 'serve_desktop_client'
        code = f'import sys;sys.path.insert(0,sys.argv[1]);import https_fixture;https_fixture.{mode}(sys.argv[2],port=int(sys.argv[3]))'
        with (self.directory / 'gateway.log').open('a') as log:
            process = subprocess.Popen([sys.executable, '-c', code, str(SCRIPT.parent),
                                        str(self.tls), str(port)], env=environment,
                                       stdout=log, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic() + 5
                while not (self.tls / 'ready').exists():
                    self.assertIsNone(process.poll(), 'gateway startup failed')
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.01)
                yield port
            finally:
                process.terminate()
                process.wait(timeout=5)

    @contextlib.contextmanager
    def client(self, port):
        context = ssl.create_default_context(cafile=str(self.tls / 'ca.pem'))
        with socket.create_connection(('127.0.0.1', port), timeout=3) as raw:
            with context.wrap_socket(raw, server_hostname='aluminos.test') as tls:
                yield tls

    def request(self, port, method, path, body=b'', headers=()):
        fields = [('Host', 'aluminos.test'), ('Connection', 'close'),
                  ('Content-Length', str(len(body))), *headers]
        with self.client(port) as client:
            request = f'{method} {path} HTTP/1.1\r\n' + ''.join(f'{k}: {v}\r\n' for k, v in fields)
            client.sendall(request.encode() + b'\r\n' + body)
            response = http.client.HTTPResponse(client)
            response.begin()
            return response.status, response.getheaders(), response.read()

    def test_http_selected_server_preserves_requests_and_concurrent_stream(self):
        with self.upstream() as upstream, self.gateway(f'http://127.0.0.1:{upstream}') as gateway:
            with self.client(gateway) as stream:
                stream.sendall(b'GET /stream HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n')
                response = http.client.HTTPResponse(stream)
                response.begin()
                self.assertEqual(response.getheader('Transfer-Encoding'), 'chunked')
                self.assertEqual(response.read(8), b'data: x\n')
                status, headers, body = self.request(gateway, 'GET', '/api/config?real=1',
                    headers=[('Cookie', 'auth=existing'), ('Range', 'bytes=0-7')])
                self.assertEqual(status, 206)
                self.assertIn(('Set-Cookie', 'session=real-server; HttpOnly'), headers)
                self.assertEqual(json.loads(body), {'path': '/api/config?real=1',
                    'host': f'127.0.0.1:{upstream}', 'cookie': 'auth=existing', 'range': 'bytes=0-7'})
                self.assertEqual(self.request(gateway, 'POST', '/api/open', b'owned body')[::2],
                                 (201, b'owned body'))

    def test_https_uses_default_trust_and_checks_hostname(self):
        with self.upstream(tls=True) as upstream:
            with self.gateway(f'https://localhost:{upstream}') as gateway:
                self.assertEqual(self.request(gateway, 'GET', '/api/config')[0], 502)
            with self.gateway(f'https://localhost:{upstream}', self.directory / 'origin.pem') as gateway:
                self.assertEqual(self.request(gateway, 'GET', '/api/config')[0], 200)
            with self.gateway(f'https://127.0.0.1:{upstream}', self.directory / 'origin.pem') as gateway:
                self.assertEqual(self.request(gateway, 'GET', '/api/config')[0], 502)

    def test_ordinary_fixture_keeps_explicit_legacy_backend(self):
        with self.upstream() as upstream, self.gateway(f'http://127.0.0.1:{upstream}', legacy=True) as gateway:
            status, _, body = self.request(gateway, 'GET', '/api/config')
            self.assertEqual(status, 200)
            self.assertEqual(json.loads(body)['host'], f'127.0.0.1:{upstream}')


if __name__ == '__main__':
    unittest.main()
