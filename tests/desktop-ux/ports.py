"""Bind admission using the same reuse policy as the owned server."""
import socket


def require_port(port, reuse_address=False):
    with socket.socket() as check:
        if reuse_address:check.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
        check.bind(('127.0.0.1',port))

