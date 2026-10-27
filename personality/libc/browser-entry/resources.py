#!/usr/bin/env python3
"""Stage only existing pinned resources on Spark2. No downloads."""
import hashlib, json, shutil, socket, tarfile
from pathlib import Path
if socket.gethostname().split('.')[0] != 'spark-a862': raise SystemExit('Spark2 only')
w = Path.home()/'Projects/AluminOS-cxx-entry'
here = Path(__file__).resolve().parent
out = w/'build/x86_64-browser-entry'
root = out/'resource-bundle'
inputs = [(p, 'res/'+str(p.relative_to(w/'native-source/ladybird/Base/res'))) for p in sorted((w/'native-source/ladybird/Base/res').rglob('*')) if p.is_file()]
inputs += [(p,'res/fonts/'+p.name) for p in sorted(Path('/usr/share/fonts/truetype/liberation').glob('*.ttf'))]
inputs += [(Path('/usr/share/doc/fonts-liberation/copyright'),'licenses/fonts-liberation.copyright'), (w/'native-source/ladybird/LICENSE','licenses/ladybird.LICENSE'), (here/'fonts.conf','res/fonts.conf')]
manifest=[{'source':str(p),'destination':'/'+dest,'bytes':p.stat().st_size,'sha256':hashlib.file_digest(p.open('rb'),'sha256').hexdigest()} for p,dest in inputs]
lock=here/'resources.lock.json'
if lock.exists() and json.loads(lock.read_text()) != manifest: raise SystemExit('Resource inputs differ from pinned manifest')
out.mkdir(exist_ok=True)
(out/'resources.lock.json').write_text(json.dumps(manifest,indent=2)+'\n')
if root.exists(): shutil.rmtree(root)
for source,dest in inputs:
    target=root/dest; target.parent.mkdir(parents=True,exist_ok=True); shutil.copyfile(source,target)
with tarfile.open(out/'resources.tar','w',format=tarfile.USTAR_FORMAT) as archive:
    for _,dest in inputs:
        info=archive.gettarinfo(str(root/dest),arcname=dest)
        info.mtime=0; info.uid=info.gid=0; info.uname=info.gname=''; info.mode=0o644
        with (root/dest).open('rb') as data: archive.addfile(info,data)
(out/'resource-summary.json').write_text(json.dumps({'files':len(inputs),'bytes':sum(i['bytes'] for i in manifest),'tar_sha256':hashlib.file_digest((out/'resources.tar').open('rb'),'sha256').hexdigest()},indent=2)+'\n')
print('Pinned/staged',len(inputs),'real resources at',root)
