"""Serve the delayed-response reproduction: python3 image-response-server.py."""
import argparse
import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import struct
import time
import zlib


def png(color):
    def chunk(name, data):
        return struct.pack('>I', len(data)) + name + data + struct.pack('>I', zlib.crc32(name + data))
    pixels = (b'\x00' + bytes(color) * 32) * 32
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', 32, 32, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(pixels)) + chunk(b'IEND', b''))


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == '/':
            data = Path(__file__).with_name('superseded-image-load.html').read_bytes()
            mime = 'text/html; charset=utf-8'
        elif self.path in ('/slow-red.png', '/fast-blue.png'):
            data = png((255, 0, 0) if self.path == '/slow-red.png' else (0, 0, 255))
            mime = 'image/png'
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header('Content-Type', mime)
        self.send_header('Content-Length', str(len(data)))
        self.send_header('Cache-Control', 'no-store')
        self.end_headers()
        self.wfile.flush()
        if self.path == '/slow-red.png':
            time.sleep(.5)
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--port', type=int, default=17854)
    args = parser.parse_args()
    ThreadingHTTPServer(('127.0.0.1', args.port), Handler).serve_forever()
