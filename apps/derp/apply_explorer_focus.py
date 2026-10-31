#!/usr/bin/env python3
"""Apply the pinned public-DOM explorer fix only in this checkout's cache copy."""
import argparse,hashlib,subprocess
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('reference',type=Path);a=p.parse_args()
root=Path(__file__).resolve().parents[2];reference=a.reference.resolve()
if not reference.is_relative_to(root/'artifacts'):raise ValueError('dedicated checkout-root artifacts copy required')
source=reference/'src/features/explorer/virtual-directory-binding.ts'
if source.is_symlink() or not source.resolve().is_relative_to(reference):raise ValueError('copied explorer input escapes source')
def sha():return hashlib.sha256(source.read_bytes()).hexdigest()
before='94c299bce25d76e31d5715e3f582eae8c24e2a016e49e6398a0d3bd17a284fb6'
after='6a61372bb3b64d8fb5a08f977c97c052034e96f9422aecceadcc1000e1d28f79'
if sha()==before:
 subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(Path(__file__).parent/'overlays/explorer-connected-focus.patch')],cwd=reference,check=True)
if sha()!=after:raise ValueError('explorer input differs from exact preimage/postimage')
print('copied explorer connected focus',after)
