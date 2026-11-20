"""Receive one early boot journal over TCP and echo the saved bytes to the guest."""
import argparse
import os
from pathlib import Path
import socket
import tempfile
import itertools
import hmac


def receive(connection, directory, reboot_key=None):
    with connection.makefile('rb') as stream:
        header = stream.read(4)
        size = int.from_bytes(header, 'big')
        if len(header) != 4 or not 0 < size <= 16384:
            raise ValueError('invalid boot journal length')
        data = stream.read(size)
        if len(data) != size:
            raise EOFError('incomplete boot journal')
        with tempfile.NamedTemporaryFile(dir=directory, prefix='boot-', suffix='.log', delete=False) as output:
            output.write(data)
        if reboot_key is None:
            connection.sendall(header + data)
        else:
            if b"AluminOS: boot challenge " not in data:
                raise ValueError("guest did not advertise reboot authentication")
            tag=hmac.digest(reboot_key,b"AluminOS early reboot v1"+header+data,"sha256")
            connection.sendall(bytes([255])+tag)
            if stream.read(7)!=b"REBOOT\n":
                raise ValueError("guest did not acknowledge reboot")
            connection.sendall(b"!")
            print("guest acknowledged reboot",flush=True)
        return Path(output.name)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('address', help='local IPv4 address on the debugging network')
    parser.add_argument('directory', type=Path, help='existing output directory')
    parser.add_argument('--port', type=int, default=0)
    parser.add_argument('--reboot-once',type=Path,metavar='KEY',help='request one early reboot and collect the next boot journal')
    parser.add_argument('--retain', type=int, help='keep this many early journals in the output directory')
    parser.add_argument('--serve', action='store_true', help='keep receiving journals across boot phases and reboots')
    args = parser.parse_args()
    if args.retain is not None and args.retain < 1: parser.error("retention must be positive")
    key=args.reboot_once.read_bytes() if args.reboot_once else None
    if key is not None and len(key)!=32: parser.error("expected a 32-byte key")
    activated = (os.environ.get("LISTEN_PID") == str(os.getpid()) and
                 os.environ.get("LISTEN_FDS") == "1")
    with (socket.socket(fileno=3) if activated else socket.socket()) as listener:
        if not activated:
            listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            listener.bind((args.address, args.port))
            listener.listen(1)
        print('%s:%d' % listener.getsockname(), flush=True)
        commands = [key, None] if key is not None else [None]
        for command in itertools.chain(commands, itertools.repeat(None) if args.serve else ()):
            connection, peer = listener.accept()
            with connection:
                connection.settimeout(20)
                try:
                    saved = receive(connection,args.directory,command)
                    print(f'{peer[0]} -> {saved}',flush=True)
                    if args.retain:
                        runs = sorted(args.directory.glob('boot-*.log'), key=lambda p: p.stat().st_mtime_ns, reverse=True)
                        for old in runs[args.retain:]:
                            old.unlink()
                except (OSError, ValueError, EOFError) as error:
                    if not args.serve:
                        raise
                    print(f'{peer[0]}: {error}', flush=True)
