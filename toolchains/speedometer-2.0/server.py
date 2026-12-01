#!/usr/bin/env python3
"""Serve the authenticated, unmodified official Speedometer 2.0 over HTTPS."""
import argparse
import hashlib
import http.server
import json
import mimetypes
import os
from pathlib import Path
import re
import socket
import socketserver
import ssl
import stat
import threading
import time
from urllib.parse import unquote_to_bytes, urlsplit

REVISION = '67c14ad5dc159daa71b48d3a5a6d354edd87d7b2'
# The pinned preparer's exact manifest is the serving authority.
MANIFEST_SHA256 = '72aaeb45e871aacc65a3cc062254be8f6c23a4cb5f8e201f86292d18b8415c2f'
SHARED_MANIFEST_SHA256 = '2e4bafb8ad4ff50289f08294c0ac8c70cc197c8fd38a20da9613fe151d5ac2dd'
STATISTICS_SHA256 = '7dea4fca2a81db14e9f432148b2fb740f476356c7032224f14596d4dca744bfa'
MAX_FILE_BYTES = 64 * 1024 * 1024
MAX_CLIENTS = 4
SOCKET_TIMEOUT = 10


def digest(data):
    return hashlib.sha256(data).hexdigest()


def authenticate(root):
    root = Path(root)
    if root.is_symlink() or not root.is_dir():
        raise ValueError('root must be a real directory')
    root = root.resolve(strict=True)
    raw = (root.parent / 'files.sha256').read_bytes()
    if digest(raw) != MANIFEST_SHA256:
        raise ValueError('prepared manifest SHA256 mismatch')
    prepared = json.loads((root.parent / 'prepared.json').read_text())
    if (prepared['revision'], prepared['version'], prepared['files'], prepared['file_manifest_sha256']) != (REVISION, '2.0', 563, MANIFEST_SHA256):
        raise ValueError('unexpected prepared distribution identity')
    files = {}
    for line in raw.decode('utf-8').splitlines():
        sha, relative = line.split('  ', 1)
        parts = relative.split('/')
        if not re.fullmatch('[0-9a-f]{64}', sha) or any(p in ('', '.', '..') for p in parts) or relative in files:
            raise ValueError('unsafe/duplicate manifest entry')
        files[relative] = sha
    actual = set()
    for directory, directories, names in os.walk(root, followlinks=False):
        for name in directories + names:
            path = Path(directory) / name
            if path.is_symlink():
                raise ValueError(f'symlink in upstream tree: {path}')
        for name in names:
            path = Path(directory) / name
            if not path.is_file() or path.stat().st_size > MAX_FILE_BYTES:
                raise ValueError(f'nonregular/oversized upstream file: {path}')
            relative = path.relative_to(root).as_posix()
            actual.add(relative)
            if files.get(relative) != digest(path.read_bytes()):
                raise ValueError(f'upstream content mismatch: {relative}')
    if len(files) != 563 or actual != files.keys():
        raise ValueError('prepared tree file set mismatch')
    return root, files


def relative_path(target):
    if len(target) > 4096 or re.search(r'%(?![0-9a-fA-F]{2})', target):
        raise ValueError('invalid request target')
    parsed = urlsplit(target)
    if parsed.scheme or parsed.netloc or parsed.fragment:
        raise ValueError('origin-form request required')
    path = unquote_to_bytes(parsed.path).decode('utf-8', 'strict')
    if not path.startswith('/speedometer/') or '\\' in path or '\0' in path:
        raise ValueError('invalid static prefix/path')
    relative = path[len('/speedometer/'):]
    parts = relative.split('/')
    if parts[-1] == '':
        parts.pop()
    if any(part in ('', '.', '..') for part in parts):
        raise ValueError('unsafe path component')
    return parts


def authenticate_shared(root):
    shared = root.parent/'shared'
    manifest = (root.parent/'shared-files.sha256').read_bytes()
    if digest(manifest) != SHARED_MANIFEST_SHA256:
        raise ValueError('shared resource manifest mismatch')
    prepared = json.loads((root.parent/'prepared.json').read_text())
    if prepared.get('shared_manifest_sha256') != SHARED_MANIFEST_SHA256:
        raise ValueError('missing shared resource provenance')
    if shared.is_symlink() or not shared.is_dir() or sorted(p.name for p in shared.iterdir()) != ['statistics.js']:
        raise ValueError('unexpected shared resource tree')
    fd = os.open(shared, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    files = {'statistics.js': STATISTICS_SHA256}
    try:
        read_file(fd, files, ['statistics.js'])
    finally:
        os.close(fd)
    return shared, files


def read_request(root_fd, files, shared_fd, shared_files, target):
    # Only this exact additional upstream URL is admitted; no parent traversal.
    if target == '/resources/statistics.js':
        relative, data, sha = read_file(shared_fd, shared_files, ['statistics.js'])
        return 'shared/'+relative, data, sha
    return read_file(root_fd, files, relative_path(target))


def content_type(name):
    suffix = Path(name).suffix.lower()
    if suffix in ('.js', '.mjs'):
        return 'text/javascript'
    if suffix == '.html':
        return 'text/html; charset=utf-8'
    if suffix == '.css':
        return 'text/css; charset=utf-8'
    return mimetypes.guess_type(name)[0] or 'application/octet-stream'


def read_file(root_fd, files, parts):
    directory = os.dup(root_fd)
    try:
        for part in parts[:-1]:
            following = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=directory)
            os.close(directory)
            directory = following
        name = parts[-1] if parts else 'index.html'
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=directory)
        if stat.S_ISDIR(os.fstat(fd).st_mode):
            try:
                following = os.open('index.html', os.O_RDONLY | os.O_NOFOLLOW, dir_fd=fd)
            finally:
                os.close(fd)
            fd = following
            parts = parts + ['index.html']
        elif not parts:
            parts = ['index.html']
        with os.fdopen(fd, 'rb') as source:
            info = os.fstat(source.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_FILE_BYTES:
                raise ValueError('not a bounded regular file')
            data = source.read(MAX_FILE_BYTES + 1)
        relative = '/'.join(parts)
        sha = digest(data)
        if len(data) > MAX_FILE_BYTES or files.get(relative) != sha:
            raise ValueError('requested file differs from authenticated tree')
        return relative, data, sha
    finally:
        os.close(directory)


def deadline_diagnostic(data):
    """Make a separately recorded diagnostic response; original files stay frozen.

    Boundaries surround each scored step. They include the synchronous-to-async
    gap (where JS cannot dispatch another timer), and marker-call overhead. This
    is diagnostic phase attribution, not an alternative official score.
    """
    start = b"    self._writeMark(suite.name + '.' + test.name + '-start');"
    end = b"        self._writeMark(suite.name + '.' + test.name + '-async-end');"
    if data.count(start) != 1 or data.count(end) != 1:
        raise ValueError('diagnostic boundary source mismatch')
    return data.replace(start, b"    performance.mark('aluminos:deadline:start');\n" + start).replace(
        end, end + b"\n        performance.mark('aluminos:deadline:end');")


def serve(root, tls_directory, log_directory, blank_page=False, deadline_trace=False):
    observer = Path(__file__).with_name('result-observer.js')
    root, files = authenticate(root)  # Authenticate all bytes before socket bind.
    shared, shared_files = authenticate_shared(root)
    tls_directory, log_directory = Path(tls_directory), Path(log_directory)
    log_directory.mkdir(parents=True, exist_ok=True)
    diagnostic = None
    if deadline_trace:
        original = (root/'resources/benchmark-runner.js').read_bytes()
        diagnostic = deadline_diagnostic(original)
        (log_directory/'diagnostic-benchmark-runner.js').write_bytes(diagnostic)
        (log_directory/'deadline-diagnostic.json').write_text(json.dumps(dict(
            diagnostic_only=True, official_score=False, phases=480,
            original_sha256=digest(original), served_sha256=digest(diagnostic),
            boundary='before step start mark through after async end mark; marker overhead disclosed'))+'\n')
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(tls_directory / 'server.pem', tls_directory / 'server.key')
    root_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    shared_fd = os.open(shared, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    lock = threading.Lock()
    connection_timing = threading.local()
    log = (log_directory / 'requests.jsonl').open('x', buffering=1)
    def record(value):
        with lock:
            log.write(json.dumps(value, ensure_ascii=True) + '\n')
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = 'HTTP/1.1'
        def log_message(self, *args):
            pass
        def respond(self, status, data=b'', mime='text/plain', relative=None, sha=None):
            response_begin = time.monotonic_ns()
            self.close_connection = True
            self.send_response(status)
            self.send_header('Content-Type', mime)
            self.send_header('Content-Length', str(len(data)))
            self.send_header('Connection', 'close')
            self.send_header('X-Content-Type-Options', 'nosniff')
            self.end_headers()
            if self.command != 'HEAD':
                self.wfile.write(data)
            response_end = time.monotonic_ns()
            record(dict(method=self.command, target=self.path, host=self.headers.get_all('Host'),
                        path=relative, status=status, length=len(data), sha256=sha,
                        clock='CLOCK_MONOTONIC', peer=list(self.client_address),
                        tls_begin_ns=connection_timing.begin, tls_end_ns=connection_timing.end,
                        tls_version=self.connection.version(), tls_cipher=self.connection.cipher(),
                        tls_session_reused=self.connection.session_reused,
                        request_begin_ns=self.request_begin_ns,
                        response_begin_ns=response_begin, response_end_ns=response_end))
        def do_GET(self):
            self.request_begin_ns = time.monotonic_ns()
            if blank_page and self.path == '/page-load-blank' and self.headers.get_all('Host') == ['aluminos.test']:
                data=b'<!doctype html><title>Ready</title>'
                self.respond(200,data,'text/html; charset=utf-8',relative='fixture:page-load-blank',sha=digest(data))
                return
            if self.headers.get_all('Host') != ['aluminos.test']:
                self.respond(400)
                return
            if self.path == '/qualification-observer.js':
                self.respond(200,observer.read_bytes(),'text/javascript')
                return
            if self.path == '/qualification-ready':
                (log_directory/'qualification-ready').write_text('focused\n')
                self.respond(200)
                return
            try:
                relative, data, sha = read_request(root_fd, files, shared_fd, shared_files, self.path)
            except (ValueError, UnicodeError):
                self.respond(400)
            except (FileNotFoundError, NotADirectoryError):
                self.respond(404)
            except OSError:
                self.respond(403)
            else:
                if diagnostic is not None and relative == 'resources/benchmark-runner.js':
                    data, sha = diagnostic, digest(diagnostic)
                self.respond(200, data, content_type(relative), relative, sha)
        def do_POST(self):
            self.request_begin_ns = time.monotonic_ns()
            if self.path != '/qualification-result' or self.headers.get_all('Host') != ['aluminos.test'] or self.headers.get_all('Origin') != ['https://aluminos.test']:
                self.respond(403)
                return
            try:
                length = int(self.headers['Content-Length'])
                if not 0 < length <= 1024*1024: raise ValueError()
                data = self.rfile.read(length)
                if len(data) != length: raise ValueError()
                json.loads(data)
            except (TypeError, ValueError):
                self.respond(400)
                return
            with lock:
                result = log_directory/'speedometer-result.json'
                if result.exists(): accepted = False
                else:
                    pending = result.with_suffix('.tmp')
                    pending.write_bytes(data)
                    pending.replace(result)
                    accepted = True
            self.respond(200 if accepted else 409)
        do_HEAD = do_GET
    class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
        daemon_threads = False
        block_on_close = True
        request_queue_size = MAX_CLIENTS
        allow_reuse_address = True
        slots = threading.BoundedSemaphore(MAX_CLIENTS)
        def process_request(self, request, client_address):
            if not self.slots.acquire(blocking=False):
                request.close()
                return
            try:
                super().process_request(request, client_address)
            except BaseException:
                self.slots.release()
                raise
        def process_request_thread(self, request, client_address):
            request.settimeout(SOCKET_TIMEOUT)
            try:
                # TLS handshake occupies one of the same four bounded workers.
                with context.wrap_socket(request, server_side=True, do_handshake_on_connect=False) as secure:
                    # Also bound total lifetime, so a slow client cannot retain
                    # a worker by sending a byte before each inactivity timeout.
                    def expire():
                        try:
                            secure.shutdown(socket.SHUT_RDWR)
                        except OSError:
                            pass
                    deadline = threading.Timer(SOCKET_TIMEOUT, expire)
                    deadline.daemon = True
                    deadline.start()
                    try:
                        connection_timing.begin = time.monotonic_ns()
                        secure.do_handshake()
                        connection_timing.end = time.monotonic_ns()
                        self.finish_request(secure, client_address)
                    finally:
                        deadline.cancel()
            except (OSError, ssl.SSLError) as error:
                record(dict(event='connection-error', error=type(error).__name__))
            finally:
                self.shutdown_request(request)
                self.slots.release()
    try:
        with Server(('127.0.0.1', 8443), Handler) as server:
            (log_directory / 'ready.json').write_text(json.dumps(dict(pid=os.getpid(), bind='127.0.0.1:8443',
                root=str(root), diagnostic_deadline_trace=deadline_trace, revision=REVISION, manifest_sha256=MANIFEST_SHA256, shared_manifest_sha256=SHARED_MANIFEST_SHA256, files=len(files), shared_files=len(shared_files), max_clients=MAX_CLIENTS, timeout_seconds=SOCKET_TIMEOUT)) + '\n')
            server.serve_forever(poll_interval=0.05)
    finally:
        os.close(root_fd)
        os.close(shared_fd)
        log.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root', type=Path)
    parser.add_argument('tls_directory', type=Path)
    parser.add_argument('log_directory', type=Path)
    parser.add_argument('--blank-page', action='store_true')
    parser.add_argument('--deadline-trace', action='store_true')
    args = parser.parse_args()
    serve(args.root, args.tls_directory, args.log_directory, args.blank_page, args.deadline_trace)
