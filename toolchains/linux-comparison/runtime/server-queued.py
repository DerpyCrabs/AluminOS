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


def serve(root, tls_directory, log_directory):
    root, files = authenticate(root)  # Authenticate all bytes before socket bind.
    tls_directory, log_directory = Path(tls_directory), Path(log_directory)
    log_directory.mkdir(parents=True, exist_ok=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(tls_directory / 'server.pem', tls_directory / 'server.key')
    root_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    lock = threading.Lock()
    log = (log_directory / 'requests.jsonl').open('x', buffering=1)
    def record(value):
        with lock:
            log.write(json.dumps(value, ensure_ascii=True) + '\n')
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = 'HTTP/1.1'
        def log_message(self, *args):
            pass
        def respond(self, status, data=b'', mime='text/plain', relative=None, sha=None):
            self.close_connection = True
            self.send_response(status)
            self.send_header('Content-Type', mime)
            self.send_header('Content-Length', str(len(data)))
            self.send_header('Connection', 'close')
            self.send_header('X-Content-Type-Options', 'nosniff')
            self.end_headers()
            if self.command != 'HEAD':
                self.wfile.write(data)
            record(dict(method=self.command, target=self.path, host=self.headers.get_all('Host'),
                        path=relative, status=status, length=len(data), sha256=sha))
        def do_GET(self):
            if self.headers.get_all('Host') != ['aluminos.test']:
                self.respond(400)
                return
            try:
                parts = relative_path(self.path)
                relative, data, sha = read_file(root_fd, files, parts)
            except (ValueError, UnicodeError):
                self.respond(400)
            except (FileNotFoundError, NotADirectoryError):
                self.respond(404)
            except OSError:
                self.respond(403)
            else:
                self.respond(200, data, content_type(relative), relative, sha)
        do_HEAD = do_GET
    class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
        daemon_threads = False
        block_on_close = True
        request_queue_size = MAX_CLIENTS
        allow_reuse_address = True
        slots = threading.BoundedSemaphore(MAX_CLIENTS)
        def process_request(self, request, client_address):
            if not self.slots.acquire(blocking=False):
                # One accept-loop waiter; keep the same four TLS workers and
                # bounded backlog instead of dropping a concurrent handshake.
                started = time.monotonic_ns()
                admitted = self.slots.acquire(timeout=SOCKET_TIMEOUT)
                record(dict(event='admission-queued', admitted=admitted,
                            wait_ns=time.monotonic_ns() - started))
                if not admitted:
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
                        secure.do_handshake()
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
                root=str(root), revision=REVISION, manifest_sha256=MANIFEST_SHA256, files=len(files), max_clients=MAX_CLIENTS, timeout_seconds=SOCKET_TIMEOUT)) + '\n')
            server.serve_forever(poll_interval=0.05)
    finally:
        os.close(root_fd)
        log.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root', type=Path)
    parser.add_argument('tls_directory', type=Path)
    parser.add_argument('log_directory', type=Path)
    args = parser.parse_args()
    serve(args.root, args.tls_directory, args.log_directory)
