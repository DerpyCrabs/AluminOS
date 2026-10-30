#!/usr/bin/env python3
"""Build a pinned compatibility overlay in a dedicated copied derp checkout."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import os
parser=argparse.ArgumentParser()
parser.add_argument('reference',type=Path)
parser.add_argument('--bun',type=Path,required=True)
args=parser.parse_args()
reference=args.reference.resolve();bun=args.bun.resolve();here=Path(__file__).resolve().parent
if 'artifacts' not in reference.parts or reference==Path('/home/crab/Projects/derp-media-server'):
    raise SystemExit('use an ignored dedicated copy, never the original reference')
source=reference/'src/lib/api/sse-shared-worker-client.ts'
digest=hashlib.sha256(source.read_bytes()).hexdigest()
if digest not in ('a0d8c8baaccf518f098774c0626956b7b4a63d51721a312f25c7e4f5a6f3fd60','48aae46dd22b9ad1f716e0bde2799255d5e54d602f5aff5bc1d9b1de062352c7'):
    raise SystemExit('reference differs from pinned preimage/postimage; no fuzzy patch')
if digest=='a0d8c8baaccf518f098774c0626956b7b4a63d51721a312f25c7e4f5a6f3fd60':
    archive=reference.parent/'frontend-before-compatibility'
    shutil.copytree(reference/'dist/client',archive)
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'overlays/shared-worker-fallback.patch')],cwd=reference,check=True)
env=dict(os.environ,DERP_TEST_REFERENCE=str(reference))
for case in ['native unsupported worker','unexpected constructor errors']:
    subprocess.run([str(bun),'test','--tsconfig-override',str(reference/'tsconfig.json'),'--test-name-pattern',case,str(here/'tests/shared-worker.test.ts')],cwd=reference,env=env,check=True)
subprocess.run([str(bun),'run','build:client'],cwd=reference,env=dict(os.environ,PATH=str(bun.parent)+':'+os.environ['PATH']),check=True)
