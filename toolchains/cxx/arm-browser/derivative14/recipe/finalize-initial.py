import hashlib,json,os,subprocess
from pathlib import Path
base=Path('/home/crab/Projects/AluminOS-cxx-arm');out=base/'refresh-14';inputs=out/'inputs-14';inputs.chmod(0o755)
llvm=base/'browser-base/host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(base/'browser-base/host/usr/lib/aarch64-linux-gnu')
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def save(n,v):(out/n).write_text(json.dumps(v,indent=2)+'\n')
for lib,names in [('liblagom-web.a',['RenderingThread.cpp','BackingStoreManager.cpp']),('liblagom-webview.a',['NativeView.cpp'])]:
 args=list(map(str,[llvm/'llvm-ar','rDs',inputs/lib,*[out/(n+'.o') for n in names]]));save('corrected-archive-'+lib+'.command.json',args)
 r=subprocess.run(args,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
 (out/('corrected-archive-'+lib+'.log')).write_text(r.stdout);(out/('corrected-archive-'+lib+'.status')).write_text(str(r.returncode)+'\n');assert r.returncode==0
records=json.loads((base/'recipe14/inputs13-manifest.json').read_text())
for r in records:
 p=inputs/r['name'];r['source']=str(p);r['sha256']=sha(p)
 if 'bytes' in r:r['bytes']=p.stat().st_size
save('inputs-manifest.json',records)
save('tools.json',{n:sha(llvm/n) for n in ('clang++','llvm-ar','llvm-readelf')})
save('configuration.json',dict(jobs=1,base='inputs-13',define='ALUMINOS_NATIVE_SURFACES=1',changed_members={'liblagom-web.a':['RenderingThread.cpp.o','BackingStoreManager.cpp.o'],'liblagom-webview.a':['NativeView.cpp.o']},guest_acceptance=False,initial_archive_failure='copied directory mode 0555, corrected to 0755; compiled objects unchanged'))
