"""Real HTTP/TLS tests for the host gateway; no guest or application server starts."""
import contextlib
import hashlib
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
            serve.assert_called_once_with('/prepared/tls', handshake_timeout=None, port=18444,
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
            with self.server.stream_lock:
                self.server.stream_count += 1
            try:
                self.wfile.write(b'8\r\ndata: x\n\r\n')
                self.wfile.flush()
                self.server.stream_release.wait()
                self.wfile.write(b'0\r\n\r\n')
            except OSError:
                pass
            finally:
                with self.server.stream_lock:
                    self.server.stream_count -= 1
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
        if self.path == '/large':
            remaining = size = int(self.headers['Content-Length'])
            digest = hashlib.sha256()
            while remaining:
                chunk = self.rfile.read(min(65536, remaining))
                if not chunk:
                    return
                digest.update(chunk)
                remaining -= len(chunk)
                self.server.body_progress.set()
            payload = json.dumps({'size': size, 'sha256': digest.hexdigest()}).encode()
        else:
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
        server.stream_lock = threading.Lock()
        server.stream_count = 0
        server.body_progress = threading.Event()
        self.backend = server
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
    def gateway(self, origin, trust=None, legacy=False, shell_input=False):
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
        mode = 'serve' if legacy or shell_input else 'serve_desktop_client'
        extra = ',shell_input=True' if shell_input else ''
        if shell_input and not legacy:
            extra += ',app_server=__import__("os").environ["ALUMINOS_APP_SERVER"]'
        code = f'import sys;sys.path.insert(0,sys.argv[1]);import https_fixture;https_fixture.{mode}(sys.argv[2],port=int(sys.argv[3]){extra})'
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

    def test_response_timing_retains_exact_legacy_line_and_body_completion(self):
        with self.upstream() as upstream, self.gateway(f'http://127.0.0.1:{upstream}') as gateway:
            status, _, body = self.request(gateway, 'GET', '/timing')
            self.assertEqual(status, 200)
            deadline=time.monotonic()+3
            while True:
                log=(self.directory/'gateway.log').read_text()
                rows=[json.loads(line.removeprefix('DERP-TIMING ')) for line in log.splitlines() if line.startswith('DERP-TIMING ')]
                matching=[row for row in rows if row['path']=='/timing']
                if matching:break
                self.assertLess(time.monotonic(),deadline)
                time.sleep(.01)
            self.assertIn('DERP GET /timing status=200\n',log)
            row=matching[0]
            self.assertTrue(row['complete'])
            self.assertEqual(row['bytes'],len(body))
            self.assertLessEqual(row['start_ns'],row['headers_ns'])
            self.assertLessEqual(row['headers_ns'],row['end_ns'])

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

    def test_controlled_shell_routes_coexist_with_app_proxy(self):
        nonce = (self.tls / 'https-nonce').read_text()
        for legacy in (False, True):
            with self.subTest(legacy=legacy), self.upstream() as upstream, self.gateway(
                    f'http://127.0.0.1:{upstream}', legacy=legacy, shell_input=True) as gateway:
                status, _, body = self.request(gateway, 'GET', '/shell-input')
                self.assertEqual(status, 200)
                self.assertEqual(body, fixture.shell_input_page(nonce))
                status, _, body = self.request(gateway, 'GET', '/browser-progress')
                self.assertEqual(status, 200)
                self.assertEqual(body, fixture.browser_progress_page(nonce))
                self.assertIn(b'requestAnimationFrame(pulse)', body)
                self.assertIn(b'System clipboard', body)
                self.assertIn(nonce.encode(), body)
                for path, visit in (('/shell-navigation/a', 1), ('/shell-navigation/b', 2)):
                    status, headers, body = self.request(gateway, 'GET', path)
                    self.assertEqual(status, 200)
                    self.assertIn(('Cache-Control', 'no-store'), headers)
                    self.assertEqual(body, fixture.shell_navigation_page(nonce, path[-1], visit)[0])
                for path in ('/desktop', '/api/files?dir=', '/assets/client.js',
                             '/shell-input?app=1', '/shell-navigation/c', '/shell-input/extra'):
                    status, _, body = self.request(gateway, 'GET', path)
                    self.assertEqual(status, 200)
                    self.assertEqual(json.loads(body)['path'], path)
                # The finite GET fixture does not take over application writes.
                self.assertEqual(self.request(gateway, 'POST', '/shell-input', b'app body')[::2],
                                 (201, b'app body'))

    def test_desktop_client_does_not_intercept_controlled_fixture_names(self):
        with self.upstream() as upstream, self.gateway(f'http://127.0.0.1:{upstream}') as gateway:
            for path in ('/shell-input', '/shell-navigation/a', '/shell-navigation/b', '/browser-progress'):
                status, _, body = self.request(gateway, 'GET', path)
                self.assertEqual(status, 200)
                self.assertEqual(json.loads(body)['path'], path)

    def test_https_uses_default_trust_and_checks_hostname(self):
        with self.upstream(tls=True) as upstream:
            with self.gateway(f'https://localhost:{upstream}') as gateway:
                self.assertEqual(self.request(gateway, 'GET', '/api/config')[0], 502)
            with self.gateway(f'https://localhost:{upstream}', self.directory / 'origin.pem') as gateway:
                self.assertEqual(self.request(gateway, 'GET', '/api/config')[0], 200)
            with self.gateway(f'https://127.0.0.1:{upstream}', self.directory / 'origin.pem') as gateway:
                self.assertEqual(self.request(gateway, 'GET', '/api/config')[0], 502)

    def test_large_body_is_streamed_exactly_over_tls_to_tls_origin(self):
        with self.upstream(tls=True) as upstream, self.gateway(
                f'https://localhost:{upstream}', self.directory / 'origin.pem') as gateway:
            size = 20 * 1024 * 1024 + 17
            digest = hashlib.sha256()
            with self.client(gateway) as client:
                client.sendall(f'POST /large HTTP/1.1\r\nHost: aluminos.test\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n'.encode())
                first = b'x' * 65536
                client.sendall(first)
                digest.update(first)
                # The origin must receive bytes before the rest of the upload
                # exists; merely removing a cap while buffering would fail.
                self.assertTrue(self.backend.body_progress.wait(3))
                remaining = size - len(first)
                while remaining:
                    chunk = b'actual upload\x00\xff' * min(4096, (remaining + 14) // 15)
                    chunk = chunk[:remaining]
                    digest.update(chunk)
                    client.sendall(chunk)
                    remaining -= len(chunk)
                response = http.client.HTTPResponse(client)
                response.begin()
                self.assertEqual(response.status, 201)
                self.assertEqual(json.loads(response.read()),
                                 {'size': size, 'sha256': digest.hexdigest()})

    def test_more_than_32_open_streams_allow_another_request(self):
        with self.upstream() as upstream, self.gateway(f'http://127.0.0.1:{upstream}') as gateway:
            with contextlib.ExitStack() as streams:
                for _ in range(35):
                    stream = streams.enter_context(self.client(gateway))
                    stream.sendall(b'GET /stream HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n')
                    response = http.client.HTTPResponse(stream)
                    response.begin()
                    self.assertEqual(response.status, 200)
                    self.assertEqual(response.read(8), b'data: x\n')
                    streams.callback(response.close)
                self.assertEqual(self.backend.stream_count, 35)
                self.assertEqual(self.request(gateway, 'GET', '/api/config')[0], 200)
                self.assertEqual(self.backend.stream_count, 35)

    def test_short_body_and_invalid_framing_are_rejected(self):
        with self.upstream() as upstream, self.gateway(f'http://127.0.0.1:{upstream}') as gateway:
            context = ssl.create_default_context(cafile=str(self.tls / 'ca.pem'))
            incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
            client = context.wrap_bio(incoming, outgoing, server_hostname='aluminos.test')
            with socket.create_connection(('127.0.0.1', gateway), timeout=3) as transport:
                def flush():
                    while outgoing.pending:
                        transport.sendall(outgoing.read())
                while True:
                    try:
                        client.do_handshake()
                        flush()
                        break
                    except ssl.SSLWantReadError:
                        flush()
                        incoming.write(transport.recv(65536))
                client.write(b'POST /large HTTP/1.1\r\nHost: aluminos.test\r\nContent-Length: 100\r\n\r\nabc')
                flush()
                # Send a valid TLS close_notify while retaining the read side.
                # A TCP half-close alone instead creates a TLS truncation error.
                try:
                    client.unwrap()
                except ssl.SSLWantReadError:
                    pass
                flush()
                response = bytearray()
                while True:
                    try:
                        chunk = client.read(65536)
                        if not chunk:
                            break
                        response.extend(chunk)
                    except ssl.SSLWantReadError:
                        chunk = transport.recv(65536)
                        if not chunk:
                            incoming.write_eof()
                        else:
                            incoming.write(chunk)
                    except ssl.SSLZeroReturnError:
                        break
                    except ssl.SSLEOFError:
                        break
                self.assertTrue(response.startswith(b'HTTP/1.1 400 '), response)
                self.assertIn(b'Incomplete request body', response)
            for framing in [b'Content-Length: -1', b'Content-Length: nope',
                            b'Content-Length: 0\r\nContent-Length: 0',
                            b'Transfer-Encoding: chunked\r\nContent-Length: 0']:
                with self.subTest(framing=framing), self.client(gateway) as client:
                    client.sendall(b'POST /large HTTP/1.1\r\nHost: aluminos.test\r\n' + framing + b'\r\n\r\n')
                    response = http.client.HTTPResponse(client)
                    response.begin()
                    self.assertEqual(response.status, 400)
                    response.read()

    def test_stalled_tls_handshake_does_not_block_accepting_clients(self):
        with self.upstream() as upstream, self.gateway(f'http://127.0.0.1:{upstream}') as gateway:
            with socket.create_connection(('127.0.0.1', gateway), timeout=3):
                self.assertEqual(self.request(gateway, 'GET', '/api/config')[0], 200)

    def test_ordinary_fixture_keeps_explicit_legacy_backend(self):
        with self.upstream() as upstream, self.gateway(f'http://127.0.0.1:{upstream}', legacy=True) as gateway:
            status, _, body = self.request(gateway, 'GET', '/api/config')
            self.assertEqual(status, 200)
            self.assertEqual(json.loads(body)['host'], f'127.0.0.1:{upstream}')


if __name__ == '__main__':
    unittest.main()
