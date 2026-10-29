#!/usr/bin/env python3
"""Spark-only HTTPS and authentication checks for the complete pinned fixture."""
import argparse
from html.parser import HTMLParser
import http.client
import json
import os
from pathlib import Path
import platform
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from urllib.parse import urljoin
import server

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('root',type=Path)
p.add_argument('output',type=Path)
a = p.parse_args()
if platform.node() != 'spark-acb5': p.error('Fixture checks run only on spark-3')
root, files = server.authenticate(a.root)
shared, shared_files = server.authenticate_shared(root)
output = a.output.resolve();output.mkdir()
recipe = Path(__file__).resolve().parent
fixture = recipe.parents[1]/'xtask/https_fixture.py'
subprocess.run([sys.executable,str(fixture),'prepare',str(output/'tls')],check=True,stdout=subprocess.DEVNULL)

class Assets(HTMLParser):
    urls = []
    def handle_starttag(self,tag,attrs):
        attrs = dict(attrs)
        if tag in ('script','img') and attrs.get('src'):
            self.urls.append(urljoin('/speedometer/',attrs['src']))
        if tag=='link' and attrs.get('rel')=='stylesheet':
            self.urls.append(urljoin('/speedometer/',attrs['href']))
assets = Assets();assets.feed((root/'index.html').read_text())
assert '/resources/statistics.js' in assets.urls
assert all(url.startswith(('/speedometer/','/resources/')) for url in assets.urls)

with (output/'server.stderr').open('w') as log:
    child = subprocess.Popen([sys.executable,str(recipe/'server.py'),str(root),str(output/'tls'),str(output/'logs')],stderr=log)
    try:
        deadline = time.monotonic()+10
        while not (output/'logs/ready.json').exists():
            assert child.poll() is None, 'server exited'
            assert time.monotonic()<deadline, 'server readiness timeout'
            time.sleep(.02)
        context = ssl.create_default_context(cafile=str(output/'tls/ca.pem'))
        sessions=[]
        client_tls=[]
        def get(url, session=None):
            with socket.create_connection(('127.0.0.1',8443),timeout=5) as raw:
                with context.wrap_socket(raw,server_hostname='aluminos.test',session=session) as secure:
                    secure.sendall(f'GET {url} HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n'.encode())
                    response = http.client.HTTPResponse(secure);response.begin()
                    data=response.read()
                    sessions.append(secure.session)
                    client_tls.append((secure.version(),list(secure.cipher()),secure.session_reused))
                    return response.status,response.getheader('Content-Type'),data
        records=[]
        for url in ['/speedometer/',*assets.urls]:
            status,mime,data=get(url)
            assert status==200, (url,status)
            if url=='/resources/statistics.js': expected=(shared/'statistics.js').read_bytes()
            else: expected=(root/('/'.join(server.relative_path(url)) or 'index.html')).read_bytes()
            assert data==expected, url
            if url.endswith('.js'): assert mime=='text/javascript'
            records.append(dict(url=url,status=status,bytes=len(data),sha256=server.digest(data)))
        for url in ('/resources/../statistics.js','/resources/%2e%2e/statistics.js','/resources/no-such-file','/speedometer/../resources/statistics.js'):
            assert get(url)[0]==400,url
        assert get('/speedometer/',session=sessions[0])[0]==200
        assert client_tls[0][2] is False and client_tls[-1][2] is True, 'resumption control did not resume'
    finally:
        child.terminate();child.wait(timeout=10)
    served = [json.loads(line) for line in (output/'logs/requests.jsonl').read_text().splitlines()]
    served = [row for row in served if 'method' in row]
    assert served, 'missing response timeline'
    assert [(row['tls_version'],row['tls_cipher'],row['tls_session_reused']) for row in served]==client_tls
    for row in served:
        assert row['clock']=='CLOCK_MONOTONIC'
        stamps=[row[key] for key in ('tls_begin_ns','tls_end_ns','request_begin_ns','response_begin_ns','response_end_ns')]
        assert all(type(stamp) is int and stamp>0 for stamp in stamps)
        assert stamps==sorted(stamps), row

# The shared resource must fail closed on byte changes and symlink replacement.
with tempfile.TemporaryDirectory(dir=output) as temp:
    base=Path(temp);(base/'shared').mkdir()
    (base/'prepared.json').write_text(json.dumps({'shared_manifest_sha256':server.SHARED_MANIFEST_SHA256}))
    (base/'shared-files.sha256').write_bytes((root.parent/'shared-files.sha256').read_bytes())
    target=base/'shared/statistics.js';target.write_bytes(b'changed')
    try:server.authenticate_shared(base/'Speedometer2.0')
    except ValueError:pass
    else:raise AssertionError('changed resource accepted')
    target.unlink();target.symlink_to(shared/'statistics.js')
    try:server.authenticate_shared(base/'Speedometer2.0')
    except OSError:pass
    else:raise AssertionError('symlink resource accepted')
(output/'proof.json').write_text(json.dumps(dict(status='pass',root=str(root),
    index_assets=records,shared_manifest_sha256=server.SHARED_MANIFEST_SHA256,
    checks=['TLS verified','all direct index script/style/image assets exact original bytes',
            'traversal rejected','changed shared bytes rejected','shared symlink rejected','server reaped'],
    limitation='HTTP fixture check, not browser execution or benchmark acceptance'),indent=2)+'\n')
print('PASS: complete index assets over verified HTTPS and resource failure checks')
