#!/usr/bin/env python3
"""Convert an authenticated curl/Mozilla PEM snapshot into the embedded DER store.

Download with verified HTTPS first. No network access or implicit host roots here.
Use --check to verify the checked-in output against the retained PEM source.
"""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent

def convert(source):
    certs = [base64.b64decode(re.sub(rb'\s', b'', pem), validate=True)
             for pem in re.findall(rb'-----BEGIN CERTIFICATE-----\s*(.*?)\s*-----END CERTIFICATE-----', source, re.S)]
    if not 64 < len(certs) <= 256 or len(set(certs)) != len(certs):
        raise ValueError('unexpected root count or duplicate certificates')
    data = b''.join(len(cert).to_bytes(4, 'little') + cert for cert in certs)
    date = re.search(rb'Certificate data from Mozilla as of: ([^\r\n]+)', source).group(1).decode()
    lock = dict(source='https://curl.se/ca/cacert.pem', documentation='https://curl.se/docs/caextract.html',
                license='MPL-2.0', mozilla_snapshot=date, count=len(certs),
                pem_sha256=hashlib.sha256(source).hexdigest(),
                bundle_sha256=hashlib.sha256(data).hexdigest(),
                format='Repeated u32 little-endian DER length followed by certificate; no padding')
    return data, (json.dumps(lock, indent=2) + '\n').encode()

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('pem', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    data, lock = convert(args.pem.read_bytes())
    for name, contents in [('public-roots.bin', data), ('public-roots.lock.json', lock)]:
        path = ROOT / name
        if args.check:
            assert path.read_bytes() == contents, f'{name} differs'
        else:
            path.write_bytes(contents)
