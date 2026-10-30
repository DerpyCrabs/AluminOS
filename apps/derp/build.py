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
# Additive bridge adaptation: resolve host metadata in the app, then cross the
# native boundary as a typed Target. Legacy Qt open remains untouched.
expected={
    'src/desktop/bridge.ts':('1366b7948163e00f95f422b4837578a5df0a4e01c77a37d6026a134562604122','dca44e903985242594f3fd59c0419e8b315661760dce28e0b8d74374dc6fea61'),
    'src/desktop/DesktopPage.tsx':('84abee5507051709e227cec8d70fe9733f4246d0b67a669a6f565d2f2d2e3809','b3a57f9f53e92a15b4c6374980e49757d1228f8623944d4de448758df0894f32'),
}
actual={name:hashlib.sha256((reference/name).read_bytes()).hexdigest() for name in expected}
pristine=all(actual[name]==pins[0] for name,pins in expected.items())
patched=all(actual[name]==pins[1] for name,pins in expected.items())
if not pristine and not patched:raise SystemExit('native-open source differs from exact pre/postimages')
helper=reference/'src/desktop/aluminos-native-open.ts'
if helper.exists() and helper.read_bytes()!=(here/'frontend/native-open.ts').read_bytes():raise SystemExit('unexpected existing native-open helper')
shutil.copyfile(here/'frontend/native-open.ts',helper)
if pristine:
    shutil.copytree(reference/'dist/client',reference.parent/'frontend-before-resolved-open')
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'overlays/resolved-open.patch')],cwd=reference,check=True)
env=dict(os.environ,DERP_TEST_REFERENCE=str(reference))
for case in ['native unsupported worker','unexpected constructor errors']:
    subprocess.run([str(bun),'test','--tsconfig-override',str(reference/'tsconfig.json'),'--test-name-pattern',case,str(here/'tests/shared-worker.test.ts')],cwd=reference,env=env,check=True)
subprocess.run([str(bun),'test','--tsconfig-override',str(reference/'tsconfig.json'),str(here/'tests/native-open.test.ts')],cwd=reference,env=env,check=True)
subprocess.run([str(bun),'run','build:client'],cwd=reference,env=dict(os.environ,PATH=str(bun.parent)+':'+os.environ['PATH']),check=True)

import json
provenance={'worker_source':hashlib.sha256(source.read_bytes()).hexdigest(),'native_open':{name:hashlib.sha256((reference/name).read_bytes()).hexdigest() for name in expected},'helper':hashlib.sha256(helper.read_bytes()).hexdigest(),'bun':hashlib.sha256(bun.read_bytes()).hexdigest(),'assets':{str(p.relative_to(reference)):hashlib.sha256(p.read_bytes()).hexdigest() for p in (reference/'dist/client').rglob('*') if p.is_file()}}
(reference.parent/'frontend-compatibility-provenance.json').write_text(json.dumps(provenance,indent=2)+'\n')
