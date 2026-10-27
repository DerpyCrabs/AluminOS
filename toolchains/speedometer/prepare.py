#!/usr/bin/env python3
"""Prepare the byte-exact official Speedometer 3.1 static distribution on Spark3."""
import hashlib
import json
from pathlib import Path
import re
import socket
import sys
import tarfile
import urllib.request
from urllib.parse import urlsplit

REVISION = '1386415be8fef2f6b6bbdbe1828872471c5d802a'
SHA256 = 'cfefa818d7789ed2f2b9f3f1bf608cc35e4e8241489eef47049296ce92791313'
URL = f'https://codeload.github.com/WebKit/Speedometer/tar.gz/{REVISION}'

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def main():
    if socket.gethostname().split('.')[0] != 'spark-acb5':
        raise SystemExit('Preparation is restricted to Spark3 (spark-acb5)')
    target = Path(sys.argv[1]).resolve()
    target.mkdir(parents=True, exist_ok=False)
    archive = target / 'source.tar.gz'
    urllib.request.urlretrieve(URL, archive)
    if digest(archive) != SHA256:
        raise SystemExit('source archive SHA256 mismatch')
    with tarfile.open(archive) as source:
        source.extractall(target, filter='data')
    root = target / f'Speedometer-{REVISION}'
    entries = []
    for url in re.findall(r'url: "([^"]+)"', (root / 'resources/tests.mjs').read_text()):
        path = root / 'resources' / urlsplit(url).path
        if path.is_dir():
            path /= 'index.html'
        if not path.is_file():
            raise SystemExit(f'Missing suite entry: {url}')
        entries.append(url)
    files = {str(p.relative_to(root)): digest(p) for p in sorted(root.rglob('*')) if p.is_file()}
    (target / 'files.sha256').write_text(''.join(f'{sha}  {name}\n' for name, sha in files.items()))
    evidence = dict(version='3.1', upstream='https://github.com/WebKit/Speedometer',
                    branch='release/3.1', revision=REVISION, archive_url=URL,
                    archive_sha256=SHA256, host=socket.gethostname(),
                    root=str(root), index='index.html', suite_entries=entries,
                    files=len(files), tree_manifest_sha256=digest(target / 'files.sha256'),
                    build='none: official upstream archive contains generated workload assets',
                    modifications=[], verification='archive digest and all 32 suite entry documents; no browser run')
    (target / 'prepared.json').write_text(json.dumps(evidence, indent=2) + '\n')
    print(json.dumps(evidence, indent=2))

if __name__ == '__main__':
    main()
