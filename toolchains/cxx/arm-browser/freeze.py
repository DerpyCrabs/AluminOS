#!/usr/bin/env python3
"""Freeze authenticated ARM archive inputs on Spark1; no build or mutation."""
import argparse,hashlib,json,shutil,socket
from pathlib import Path

def digest(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()

def freeze(output, manifest):
 assert socket.gethostname().split('.')[0]=='spark-13c3','Spark1 only'
 rows=json.loads(manifest.read_text());names=[r['name'] for r in rows]
 assert len(names)==len(set(names)) and all(Path(n).name==n for n in names)
 assert not output.exists(),'Preserve prior output'
 for row in rows:assert digest(Path(row['source']))==row['sha256'],row['source']
 output.mkdir()
 for row in rows:
  dest=output/row['name'];shutil.copyfile(row['source'],dest)
  assert digest(dest)==row['sha256'];row['bytes']=dest.stat().st_size;dest.chmod(0o444)
 (output/'inputs-manifest.json').write_text(json.dumps(rows,indent=2)+'\n')
 (output/'link-inputs.txt').write_text(''.join(r['name']+'\n' for r in rows))
 (output/'provenance.json').write_text(json.dumps(dict(architecture='aarch64',manifest_sha256=digest(manifest),execution_claim=False),indent=2)+'\n')
 for p in output.iterdir():p.chmod(0o444)
 output.chmod(0o555)
if __name__=='__main__':
 p=argparse.ArgumentParser();p.add_argument('output',type=Path);p.add_argument('--manifest',type=Path,default=Path.home()/'Projects/AluminOS-cxx-arm/refresh-03/inputs-manifest.json');a=p.parse_args();freeze(a.output,a.manifest)
