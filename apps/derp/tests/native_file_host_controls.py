#!/usr/bin/env python3
"""Authenticate revised HOST helpers against the real frozen GUEST, without a capsule."""
import argparse,copy,hashlib,importlib.util,json,re,shutil
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(p):return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('invocation',type=Path);p.add_argument('output',type=Path);p.add_argument('--revision',required=True);a=p.parse_args();out=a.output.absolute();inv=a.invocation.absolute()
 if out.resolve()!=out or out.exists()or not out.is_relative_to(ROOT/'artifacts')or not re.fullmatch('[0-9a-f]{40}',a.revision):raise ValueError('fresh owned output and explicit HOST revision required')
 spec=importlib.util.spec_from_file_location('actual_host_admission',ROOT/'apps/derp/native_host_inputs.py');inputs=importlib.util.module_from_spec(spec);spec.loader.exec_module(inputs);out.mkdir(parents=True);originals={name:sha(ROOT/name)for name in inputs.HOST_FILES};source=out/'approved-source'
 for name in originals:path=source/name;path.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(ROOT/name,path)
 source_document={'version':1,'revision':a.revision,'files':originals};manifest=out/'approved-source.json';manifest.write_text(json.dumps(source_document,indent=2)+'\n')
 record={'version':1,'profile':inputs.HOST_PROFILE,'guest':{'kernel_sha256':inputs.GUEST_KERNEL,'source_manifest_sha256':inputs.GUEST_SOURCE,'candidate_selector':'contextinitialized-reserve01@'+inputs.CANDIDATES['contextinitialized-reserve01'],'frontend_manifest_sha256':inputs.FILES_FRONTEND,'library_manifest_sha256':inputs.FILES_LIBRARY},'ui':{'assets':str(ROOT/'artifacts/availability-assets01'),'manifest':str(ROOT/'artifacts/availability-assets01-manifest.json'),'manifest_sha256':inputs.geometry.UI_MANIFEST},'host':{'revision':a.revision,'source_root':str(source),'source_manifest':str(manifest),'source_manifest_sha256':sha(manifest)}};cases=[]
 def run(name,doc,expected):
  path=out/(name+'.json');path.write_text(json.dumps(doc,indent=2)+'\n')
  try:admitted=inputs.admit_host(path,sha(path),inv,inputs.GUEST_KERNEL)
  except ValueError as error:
   if expected:raise
   cases.append({'case':name,'accepted':False,'error':str(error),'manifest_sha256':sha(path)});return
  if not expected:raise AssertionError('unreviewed HOST accepted: '+name)
  assert set(admitted['files'])==inputs.HOST_FILES;cases.append({'case':name,'accepted':True,'manifest_sha256':sha(path),'files':len(admitted['files'])})
 run('approved',record,True)
 for field in ('kernel_sha256','source_manifest_sha256','candidate_selector','frontend_manifest_sha256','library_manifest_sha256'):
  doc=copy.deepcopy(record);doc['guest'][field]='0'*64;run('wrong-guest-'+field,doc,False)
 for kind in ('changed-unchanged','changed-allowed','missing-geometry','extra-module','unbound-source-file','symlink'):
  target=out/kind;shutil.copytree(source,target);doc=copy.deepcopy(record);data=copy.deepcopy(source_document);doc['host']['source_root']=str(target)
  name='scripts/shell_oracle.py'if kind=='changed-unchanged'else'apps/derp/native_host.py'
  if kind.startswith('changed'):
   path=target/name;path.chmod(0o600);path.write_bytes(path.read_bytes()+b'\n# unreviewed mutation\n');data['files'][name]=sha(path)
  elif kind=='missing-geometry':del data['files']['apps/derp/native_file_geometry.py'];(target/'apps/derp/native_file_geometry.py').unlink()
  elif kind in ('extra-module','unbound-source-file'):
   path=target/'unbound.py';path.write_bytes(b'not an allowed helper')
   if kind=='extra-module':data['files']['unbound.py']=sha(path)
  else:path=target/'apps/derp/native_file_geometry.py';path.unlink();path.symlink_to(ROOT/'apps/derp/native_file_geometry.py')
  path=out/(kind+'-source.json');path.write_text(json.dumps(data,indent=2)+'\n');doc['host']['source_manifest']=str(path);doc['host']['source_manifest_sha256']=sha(path);run(kind,doc,False)
 doc=copy.deepcopy(record);doc['ui']['manifest_sha256']='0'*64;run('wrong-profile-ui',doc,False)
 assert all(sha(ROOT/name)==pin for name,pin in originals.items());assert not(out/'capsule').exists()
 result={'scope':'real old compiledGUEST + new closedHOST source authentication only; no preparation/image/guest','revision':a.revision,'guest_kernel_sha256':inputs.GUEST_KERNEL,'guest_source_manifest_sha256':inputs.GUEST_SOURCE,'source_originals_unchanged':True,'host_files_sha256':originals,'admission_helper_sha256':sha(ROOT/'apps/derp/native_host_inputs.py'),'controls_sha256':sha(Path(__file__)),'cases':cases};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()
