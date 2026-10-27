#!/usr/bin/env python3
"""Exact, idempotent native adapter layer; Spark2 only, no build/download."""
import hashlib, json, socket, subprocess, sys
from pathlib import Path
if socket.gethostname().split('.')[0] != 'spark-a862': raise SystemExit('Spark2 only')
here=Path(__file__).resolve().parent
tree=Path(sys.argv[1]).resolve()
records=json.loads((here/'sources.lock.json').read_text())
def matches(which):
    return all(hashlib.file_digest((tree/r['path']).open('rb'),'sha256').hexdigest()==r[which] for r in records)
if matches('after'):
    print('Native quit adapter layer already matches exact pins')
elif matches('before'):
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'native-quit.patch')],cwd=tree,check=True)
    if not matches('after'): raise SystemExit('Applied source does not match pinned result')
    print('Native quit adapter layer applied with exact before/after pins')
else:
    raise SystemExit('Unknown/mixed native quit source state; refusing to overwrite')
