"""Local disposable-file NBD fixture for delayed NVMe completions in QEMU.

Fixed-newstyle negotiation and simple replies; no kernel NBD device or host disk.
The target write reaches the backing file before its reply is delayed. The log
therefore distinguishes lost/late acknowledgement from a rejected write.
"""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import socket
import stat
import struct
import tempfile
import threading
import time

MAGIC = 0x49484156454F5054
REPLY = 0x3E889045565A9
FLAGS = 1 | 4  # HAS_FLAGS | SEND_FLUSH
MAX_REQUEST = 1024 * 1024


def receive(connection, length):
    data = bytearray()
    while len(data) < length:
        chunk = connection.recv(length-len(data))
        if not chunk:
            raise EOFError('NBD peer disconnected')
        data.extend(chunk)
    return bytes(data)


class Backend:
    def __init__(self, image, log, delay=3.0, sector=1024):
        self.image = Path(image)
        if not stat.S_ISREG(self.image.stat().st_mode):
            raise ValueError('NBD fixture requires a regular disposable image')
        self.size = self.image.stat().st_size
        if not 0 <= sector*512 < self.size or not 0 < delay <= 10:
            raise ValueError('invalid delay target or duration')
        self.resources = ExitStack()
        self.closed = False
        try:
            self.log = self.resources.enter_context(Path(log).open('x'))
            self.fd = os.open(self.image, os.O_RDWR | os.O_NOFOLLOW)
            self.resources.callback(os.close, self.fd)
            self.delay, self.offset = delay, sector*512
            self.delayed = False
            self.error = None
            self.stop = threading.Event()
            directory = self.resources.enter_context(tempfile.TemporaryDirectory(prefix='aluminos-nvme-'))
            self.path = str(Path(directory)/'nbd.sock')
            self.listener = self.resources.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
            self.listener.bind(self.path)
            self.listener.listen(1)
            self.listener.settimeout(.2)
            self.connection = None
            self.thread = threading.Thread(target=self.run, name='nvme-delay-backend', daemon=True)
            self.thread.start()
        except BaseException:
            self.resources.close()
            raise

    def record(self, event, **fields):
        self.log.write(json.dumps(dict(event=event, time_ns=time.monotonic_ns(), **fields))+'\n')
        self.log.flush()

    def negotiate(self, connection):
        connection.sendall(struct.pack('>QQH', 0x4E42444D41474943, MAGIC, 3))
        flags, = struct.unpack('>I', receive(connection, 4))
        if flags & ~3 or not flags & 1:
            raise ValueError('unsupported NBD client flags')
        while True:
            magic, option, length = struct.unpack('>QII', receive(connection, 16))
            if magic != MAGIC or length > 4096:
                raise ValueError('invalid NBD option')
            payload = receive(connection, length)
            def reply(kind, data=b''):
                connection.sendall(struct.pack('>QIII', REPLY, option, kind, len(data))+data)
            if option == 2:  # ABORT
                reply(1)
                return False
            if option == 1:  # EXPORT_NAME, fallback for older QEMU
                if payload:
                    raise ValueError('unknown NBD export')
                connection.sendall(struct.pack('>QH', self.size, FLAGS)+(b'' if flags & 2 else bytes(124)))
                return True
            if option in (6, 7):  # INFO / GO
                if len(payload) < 6:
                    raise ValueError('short NBD export info')
                name_length, = struct.unpack('>I', payload[:4])
                if name_length or len(payload) != 6+2*struct.unpack('>H', payload[4:6])[0]:
                    raise ValueError('invalid NBD export info')
                reply(3, struct.pack('>HQH', 0, self.size, FLAGS))
                reply(1)
                if option == 7:
                    return True
            else:
                reply(0x80000001)  # Unsupported option; simple replies only.

    def transmit(self, connection):
        while not self.stop.is_set():
            magic, flags, command, handle, offset, length = struct.unpack('>IHHQQI', receive(connection, 28))
            if magic != 0x25609513 or flags or length > MAX_REQUEST:
                raise ValueError('invalid NBD request')
            if command == 2:
                return
            data = receive(connection, length) if command == 1 else b''
            error, response = 0, b''
            if command not in (0, 1, 3) or (command == 3 and (offset or length)):
                error = 22
            elif offset > self.size or length > self.size-offset:
                error = 22
            elif command == 0:
                response = os.pread(self.fd, length, offset)
                if len(response) != length:
                    raise OSError('short fixture read')
            elif command == 1:
                if os.pwrite(self.fd, data, offset) != length:
                    raise OSError('short fixture write')
                if offset <= self.offset < offset+length:
                    self.record('target-write', offset=offset, length=length, handle=handle)
                    if not self.delayed:
                        self.delayed = True
                        os.fsync(self.fd)
                        self.record('persisted-before-delay', handle=handle)
                        if self.stop.wait(self.delay):
                            return
                        self.record('delay-finished', handle=handle)
            else:
                os.fsync(self.fd)
            connection.sendall(struct.pack('>IIQ', 0x67446698, error, handle)+response)

    def run(self):
        try:
            while not self.stop.is_set():
                try:
                    connection, _ = self.listener.accept()
                except socket.timeout:
                    continue
                self.connection = connection
                with connection:
                    if self.negotiate(connection):
                        self.transmit(connection)
                self.record('disconnected')
                return
        except (EOFError, OSError, ValueError) as error:
            if not self.stop.is_set():
                self.error = repr(error)
                self.record('error', detail=self.error)
        finally:
            self.connection = None

    def close(self):
        if self.closed:
            return
        self.stop.set()
        connection = self.connection
        if connection is not None:
            try:
                connection.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        self.thread.join(timeout=5)
        if self.thread.is_alive():
            raise RuntimeError('NBD fixture failed to join')
        self.closed = True
        self.resources.close()
