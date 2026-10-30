#!/usr/bin/env python3
"""Real authenticated TLS with a deliberately delayed ClientHello.

Keep every case's certificates, transcripts and result under a new ignored
output directory. This is protocol qualification, not a performance benchmark.
"""
import argparse
import json
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / 'xtask/https_fixture.py'
# Isolate only the listening address; execute the genuine production CLI mode,
# timeout, SSL verifier and HTTP handler on an OS-assigned loopback port.
SERVER = r"""
import http.server,pathlib,runpy,sys
fixture,mode,directory=sys.argv[1:]
original=http.server.HTTPServer.server_bind
def bind(server):
    server.server_address=('127.0.0.1',0)
    original(server)
    pathlib.Path(directory,'test-port').write_text(str(server.server_address[1]))
http.server.HTTPServer.server_bind=bind
sys.argv=[fixture,mode,directory]
runpy.run_path(fixture,run_name='__main__')
"""


def exercise(output, mode, expected):
    directory=output/mode
    subprocess.run([sys.executable,str(FIXTURE),'prepare',str(directory)],check=True)
    with (directory/'stdout.log').open('wb') as stdout, (directory/'stderr.log').open('wb') as stderr:
        child=subprocess.Popen([sys.executable,"-c",SERVER,str(FIXTURE),mode,str(directory)],stdout=stdout,stderr=stderr)
        result={'mode':mode,'expected_success':expected,'success':False}
        try:
            deadline=time.monotonic()+5
            while not (directory/'ready').exists():
                if child.poll() is not None:raise RuntimeError('fixture exited before readiness')
                if time.monotonic()>deadline:raise TimeoutError('fixture readiness')
                time.sleep(.01)
            context=ssl.create_default_context(cafile=str(directory/'ca.pem'))
            port=int((directory/'test-port').read_text())
            with socket.create_connection(('127.0.0.1',port),timeout=10) as connection:
                # The legacy5s server expires; the Browser30s profile must still
                # authenticate this exact client and serve genuine fixture HTML.
                time.sleep(6)
                try:
                    with context.wrap_socket(connection,server_hostname='aluminos.test') as tls:
                        tls.sendall(b'GET /browser HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n')
                        data=b''
                        while block:=tls.recv(16384):data+=block
                        (directory/'response.bin').write_bytes(data)
                        nonce=(directory/'https-nonce').read_bytes()
                        assert data.startswith(b'HTTP/1.1 200 OK\r\n') and nonce in data and b'Ladybird on AluminOS' in data
                        result['success']=True
                except (ssl.SSLError,OSError) as error:
                    result['error']=repr(error)
        finally:
            if child.poll() is None:child.terminate()
            child.wait(timeout=5)
            (directory/'result.json').write_text(json.dumps(result,indent=2)+'\n')
        assert result['success']==expected,result
        if not expected:
            assert 'TimeoutError' in (directory/'stderr.log').read_text()


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--output',type=Path,required=True)
    args=parser.parse_args()
    args.output.mkdir(parents=True,exist_ok=False)
    exercise(args.output,'serve',False)
    exercise(args.output,'serve_browser',True)
    print('PASS: legacy5s rejects delayed handshake; Browser30s authenticates and serves HTTPS')


if __name__=='__main__':main()
