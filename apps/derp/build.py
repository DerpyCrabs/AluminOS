#!/usr/bin/env python3
"""Build a pinned compatibility overlay in a dedicated copied derp checkout."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import os
import sys
parser=argparse.ArgumentParser()
parser.add_argument('reference',type=Path)
parser.add_argument('--bun',type=Path,required=True)
args=parser.parse_args()
reference=args.reference.resolve();bun=args.bun.resolve();here=Path(__file__).resolve().parent
if 'artifacts' not in reference.parts or reference==Path('/home/crab/Projects/derp-media-server'):
    raise SystemExit('use an ignored dedicated copy, never the original reference')
source=reference/'src/lib/api/sse-shared-worker-client.ts'
digest=hashlib.sha256(source.read_bytes()).hexdigest()
if digest not in ('a0d8c8baaccf518f098774c0626956b7b4a63d51721a312f25c7e4f5a6f3fd60','48aae46dd22b9ad1f716e0bde2799255d5e54d602f5aff5bc1d9b1de062352c7','7206481973f738fb5011c10ae5e93a6b5042685f7ba450d774b12854cbab8f54'):
    raise SystemExit('reference differs from pinned preimage/postimage; no fuzzy patch')
if digest=='a0d8c8baaccf518f098774c0626956b7b4a63d51721a312f25c7e4f5a6f3fd60':
    archive=reference.parent/'frontend-before-compatibility'
    shutil.copytree(reference/'dist/client',archive)
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'overlays/shared-worker-fallback.patch')],cwd=reference,check=True)
# Additive bridge adaptation: resolve host metadata in the app, then cross the
# native boundary as a typed Target. Legacy Qt open remains untouched.
expected={
    'src/desktop/bridge.ts':('1366b7948163e00f95f422b4837578a5df0a4e01c77a37d6026a134562604122','dca44e903985242594f3fd59c0419e8b315661760dce28e0b8d74374dc6fea61','0f2f953c157c23d1c299830b21a8a83cdd34e936e15cd0035281f80f5c6f210f','5f463a1ac750f0df6816f4981652065a4024ca281e997e457df7661bddef12b0','5f463a1ac750f0df6816f4981652065a4024ca281e997e457df7661bddef12b0'),
    'src/desktop/DesktopPage.tsx':('84abee5507051709e227cec8d70fe9733f4246d0b67a669a6f565d2f2d2e3809','b3a57f9f53e92a15b4c6374980e49757d1228f8623944d4de448758df0894f32','51664353f73dad36c926e7360b7c13f01ca24bb39e3fe8f2f50e3e79f1bb0d92','451ff553fa5f2850dab9c3e74e2b1b576d810a2dc6f90b9a06888b79b6125470','4f0a81352affab4148ca7a291dc60e8f54458b467fefa81acb26f43e25243b73'),
    'src/features/explorer/file-tools-controller.ts':('b3a71e157445c3c88ee0550213ed6dc7956125063d7a3e3005c25396b0839836',)*3+('884479c9b06d4b6e45e9e52809f06970e6d3222d0c09b847ea2933f02d7e75ec','01cf23f87e3a57fba1349e7d189e66080ae934834da5e3557b45f46af379b4af'),
    'src/features/explorer/paste-session.ts':('6bcf2f21b05329fa40697953af873b58e1b74f0a8961b75d7f500f0b2184533d',)*4+('b32c5d6c6af923459e967922c0ac93231385eb03b4197d2974d287a25bce7c72',),
}
actual={name:hashlib.sha256((reference/name).read_bytes()).hexdigest() for name in expected}
stage=next((i for i in range(5) if all(actual[name]==pins[i] for name,pins in expected.items())),None)
if stage is None:raise SystemExit('native-open/shortcuts/paste source differs from exact stage images')
pristine=stage==0
helper=reference/'src/desktop/aluminos-native-open.ts'
if helper.exists() and helper.read_bytes()!=(here/'frontend/native-open.ts').read_bytes():raise SystemExit('unexpected existing native-open helper')
shutil.copyfile(here/'frontend/native-open.ts',helper)
if pristine:
    shutil.copytree(reference/'dist/client',reference.parent/'frontend-before-resolved-open')
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'overlays/resolved-open.patch')],cwd=reference,check=True)
shortcuts=reference/'src/desktop/aluminos-native-shortcuts.ts'
if shortcuts.exists() and shortcuts.read_bytes()!=(here/'frontend/native-shortcuts.ts').read_bytes():raise SystemExit('unexpected existing native-shortcuts helper')
shutil.copyfile(here/'frontend/native-shortcuts.ts',shortcuts)
if stage in (0,1):
    shutil.copytree(reference/'dist/client',reference.parent/'frontend-before-native-shortcuts')
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'overlays/native-shortcuts.patch')],cwd=reference,check=True)
paste=reference/'src/desktop/aluminos-native-paste.ts'
if paste.exists() and paste.read_bytes()!=(here/'frontend/native-paste.ts').read_bytes():
    if hashlib.sha256(paste.read_bytes()).hexdigest()not in ('7d480bb076dc5e579a0aaf7b82e4ccc4e89ccb71e60b5edf09191ee72ade831e','7e63e67c7489d0df2053fb60d039f329c151cdceb86b2c6895179ff830624498'):raise SystemExit('unexpected existing native-paste helper')
    shutil.copyfile(paste,reference.parent/'native-paste-before-readonly.ts')
shutil.copyfile(here/'frontend/native-paste.ts',paste)
if stage < 3:
    shutil.copytree(reference/'dist/client',reference.parent/'frontend-before-native-paste')
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'overlays/native-paste.patch')],cwd=reference,check=True)
if stage < 4:
    shutil.copytree(reference/'dist/client',reference.parent/'frontend-before-readonly-paste')
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'overlays/native-paste-readonly.patch')],cwd=reference,check=True)
for name in ('native-admin-feed','native-admin-stream'):
    destination=reference/f'src/lib/api/aluminos-{name.replace("native-admin","native")}.ts'
    content=(here/f'frontend/{name}.ts').read_bytes()
    if destination.exists() and destination.read_bytes()!=content:
        # Accept only the previous reviewed helper when upgrading the copy.
        previous={'native-admin-feed':'66001d1fb22f43b19a8af9e3c7ac713bd9511b97a3474ae44dcdbbd13ba414d6'}
        if hashlib.sha256(destination.read_bytes()).hexdigest() not in (previous.get(name), '52e10fbceef6e94d51d690f68272d2061539e9ab4d369129dc2056c6e0dd3611' if name=='native-admin-feed' else None):
            raise SystemExit(f'unexpected existing {name} helper')
    destination.write_bytes(content)
if hashlib.sha256(source.read_bytes()).hexdigest()=='48aae46dd22b9ad1f716e0bde2799255d5e54d602f5aff5bc1d9b1de062352c7':
    shutil.copytree(reference/'dist/client',reference.parent/'frontend-before-native-feed')
    subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(here/'overlays/native-admin-feed.patch')],cwd=reference,check=True)
subprocess.run([sys.executable,str(here/'apply_explorer_focus.py'),str(reference)],check=True)
env=dict(os.environ,DERP_TEST_REFERENCE=str(reference))
for case in ['native unsupported worker','unexpected constructor errors']:
    subprocess.run([str(bun),'test','--tsconfig-override',str(reference/'tsconfig.json'),'--test-name-pattern',case,str(here/'tests/shared-worker.test.ts')],cwd=reference,env=env,check=True)
subprocess.run([str(bun),'test','--tsconfig-override',str(reference/'tsconfig.json'),str(here/'tests/native-open.test.ts')],cwd=reference,env=env,check=True)
subprocess.run([str(bun),'test','--tsconfig-override',str(reference/'tsconfig.json'),str(here/'tests/native-paste.test.ts')],cwd=here,env=env,check=True)
# Keep native Event/EventTarget paired; the copied app's DOM preload replaces
# Event alone, which is incompatible with Bun's native EventTarget.
subprocess.run([str(bun),'test','--tsconfig-override',str(reference/'tsconfig.json'),str(here/'tests/native-shortcuts.test.ts')],cwd=here,env=env,check=True)
for case in ('native-admin-feed','native-admin-stream','native-admin-client','primary-feed-probe','explorer-focus'):
    subprocess.run([str(bun),'test','--tsconfig-override',str(reference/'tsconfig.json'),str(here/f'tests/{case}.test.ts')],cwd=here,env=env,check=True)
subprocess.run([str(bun),'run','build:client'],cwd=reference,env=dict(os.environ,PATH=str(bun.parent)+':'+os.environ['PATH']),check=True)

import json
provenance={'worker_source':hashlib.sha256(source.read_bytes()).hexdigest(),'explorer_focus':hashlib.sha256((reference/'src/features/explorer/virtual-directory-binding.ts').read_bytes()).hexdigest(),'native_open':{name:hashlib.sha256((reference/name).read_bytes()).hexdigest() for name in expected},'helper':hashlib.sha256(helper.read_bytes()).hexdigest(),'shortcuts':hashlib.sha256(shortcuts.read_bytes()).hexdigest(),'paste':hashlib.sha256(paste.read_bytes()).hexdigest(),'native_feed':{name:hashlib.sha256((reference/f'src/lib/api/aluminos-{name.replace("native-admin","native")}.ts').read_bytes()).hexdigest() for name in ('native-admin-feed','native-admin-stream')},'bun':hashlib.sha256(bun.read_bytes()).hexdigest(),'assets':{str(p.relative_to(reference)):hashlib.sha256(p.read_bytes()).hexdigest() for p in (reference/'dist/client').rglob('*') if p.is_file()}}
(reference.parent/'frontend-compatibility-provenance.json').write_text(json.dumps(provenance,indent=2)+'\n')
