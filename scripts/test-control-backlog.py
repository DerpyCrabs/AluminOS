#!/usr/bin/env python3
"""Exercise simultaneous authenticated control connections against a running OS."""
import argparse
import concurrent.futures
from pathlib import Path
import socket
import threading

from remote_control import control


def simultaneous_status(peer, key):
    # Keep every admitted connection open until all four have a challenge.
    # Reopening refused sockets here would hide a missing listener backlog.
    barrier = threading.Barrier(4, timeout=5)

    def status():
        barrier.wait()
        with socket.create_connection(peer, timeout=5) as connection:
            if not connection.recv(1, socket.MSG_PEEK):
                raise EOFError("closed before challenge")
            barrier.wait()
            response = control(connection, key, "status", 0, bytes(16))
            if b"network-owner=running" not in response:
                raise ValueError("missing network owner status")

    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        futures = [pool.submit(status) for _ in range(4)]
        for future in futures:
            future.result()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("peer")
    parser.add_argument("--key", type=Path, required=True)
    args = parser.parse_args()
    host, port = args.peer.rsplit(":", 1)
    simultaneous_status((host, int(port)), args.key.read_bytes())
