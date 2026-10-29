#!/usr/bin/env python3
"""Rehash every frozen native browser payload after its run."""
import argparse, hashlib, json
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__);p.add_argument('invocation',type=Path);a=p.parse_args()
def digest(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
d=a.invocation/'browser-inputs';manifest=d/'inputs-manifest.json'
rows=json.loads(manifest.read_text());assert len(rows)==78
for r in rows:
 p=d/r['name'];assert p.stat().st_size==r['bytes'] and digest(p)==r['sha256'],r['name']
print(json.dumps(dict(payloads=78,unchanged=True,manifest_sha256=digest(manifest),provenance=json.loads((d/'provenance.json').read_text())),indent=2))
