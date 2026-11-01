#!/usr/bin/env python3
"""Read-only actual failed-selection red and fresh66 style/park authentication."""
import argparse,hashlib,importlib.util,json,re,shutil
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def load(n,p):
 spec=importlib.util.spec_from_file_location(n,p);m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);return m
def main():
 parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('output',type=Path);a=parser.parse_args();out=a.output.absolute()
 if out.resolve()!=out or not out.is_relative_to(ROOT/'artifacts')or out.exists():raise ValueError('fresh owned output required')
 cap=ROOT/'artifacts/derp/native-files-focus-host01/capsule';assert sha(cap/'prepared.json')=='0d306dd27ec0d97dcf987ced45dd2d706c6f3f18880cfe701dad47b47ac159f5';serial=(cap/'serial.log').read_text(errors='replace');stages=json.loads((cap/'stages.json').read_text());start=stages['native-files-03-rows']['serial_end'];gate=load('selection_replay_gate',ROOT/'apps/derp/native_file_gate.py');geometry=load('selection_replay_geometry',ROOT/'apps/derp/native_file_geometry.py');shell=load('selection_replay_shell',ROOT/'scripts/shell_oracle.py');receipt=load('selection_replay_receipt',ROOT/'apps/derp/native_host_oracle.py');ppm=load('selection_replay_ppm',ROOT/'tests/desktop-ux/oracle.py');inputs=load('selection_replay_inputs',ROOT/'apps/derp/native_host_inputs.py');out.mkdir(parents=True);cases=[]
 control=gate.selection_control(serial,3,49,True,after=start);assert control['window_node']==17
 try:gate.selection_pointer(serial,17,(160,206),after=control['complete_end'])
 except ValueError as error:cases.append({'case':'actual0d306 release-before-pointer/modifiers0','accepted':False,'error':str(error),'serial_sha256':sha(cap/'serial.log'),'after':control['complete_end']})
 else:raise AssertionError('actual failed selection accepted')
 current=ROOT/'artifacts/derp/native-files-selection-host01/capsule';assert sha(current/'prepared.json')=='1f243c26c7f2756f0045ec4d51d748d1f6ffe8e3d5caa7f7ce8d8bd684b4b537';raw=(current/'serial.log').read_text(errors='replace');selected=json.loads((current/'native-selections.json').read_text())[0];assert selected['phase']=='pointer-attempt';bound=gate.selection_control(raw,3,49,True,after=selected['down_after']);assert bound['window_node']==17;point=tuple(value-offset for value,offset in zip(selected['point'],geometry.BODY[:2]));actual=gate.selection_pointer(raw,17,point,after=selected['pointer_after']);assert actual is not None;cases.append({'case':'actual1f243 browserCtrl2 pointer pair before any CtrlUp','accepted':True,'serial_sha256':sha(current/'serial.log'),'receipt':actual,'file_workflow_pass':False})
 for label,mutant in [('native-key4-used-as-pointer',re.sub(r'(ViewPointer [^\r\n]*modifiers:) 2',r'\1 4',raw)),('unmodified-pointer',re.sub(r'(ViewPointer [^\r\n]*modifiers:) 2',r'\1 0',raw))]:
  try:gate.selection_pointer(mutant,17,point,after=selected['pointer_after'])
  except ValueError as error:cases.append({'case':label,'accepted':False,'error':str(error)})
  else:raise AssertionError('cross-domain pointer mutant accepted')
 source=ROOT/'artifacts/derp/clipboard-abi01/fresh';frontend=ROOT/'artifacts/derp/native-files-stage01/frontend';assert geometry.authenticate_selection(frontend,source);cases.append({'case':'authenticated fresh66 source/style association','accepted':True})
 # All mutations own copies; no old source, served asset, capsule or cache changes.
 for kind in('surface','pane','theme','selection','breadcrumb','audit','provenance','javascript','stylesheet','symlink'):
  target=out/kind;proof=target/'proof';assets=target/'frontend';proof.mkdir(parents=True);assets.mkdir()
  for name in('postbuild-source-audit.json','frontend-compatibility-provenance.json'):shutil.copy2(source/name,proof/name)
  for name in geometry.SELECTION_SOURCES:path=proof/'source'/name;path.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(source/'source'/name,path)
  for name in('assets/index-Dw_jPApg.js','assets/index-Nb3VOU2U.css'):path=assets/name;path.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(frontend/name,path)
  name={'surface':'source/src/features/explorer/FileBrowserSurface.tsx','pane':'source/src/features/explorer/FileBrowserPane.tsx','theme':'source/src/globals.css','selection':'source/src/features/explorer/file-selection.ts','breadcrumb':'source/src/features/explorer/Breadcrumbs.tsx','audit':'postbuild-source-audit.json','provenance':'frontend-compatibility-provenance.json','symlink':'source/src/globals.css'}.get(kind)
  path=proof/name if name else assets/('assets/index-Dw_jPApg.js'if kind=='javascript'else'assets/index-Nb3VOU2U.css')
  if kind=='symlink':path.unlink();path.symlink_to(source/'source/src/globals.css')
  else:path.chmod(0o600);path.write_bytes(path.read_bytes()+b'\n# unreviewed style mutation\n')
  try:geometry.authenticate_selection(assets,proof)
  except ValueError as error:cases.append({'case':kind,'accepted':False,'error':str(error)})
  else:raise AssertionError('unbound selection style accepted: '+kind)
 g=geometry.authenticate(ROOT/'artifacts/availability-assets01',ROOT/'artifacts/availability-assets01-manifest.json',Path(json.loads((cap/'prepared.json').read_text())['invocation'])/'source');base=ppm.parse_ppm((cap/stages['native-library']['capture']).read_bytes());baseline=geometry.background(base,geometry.BODY)
 for name in('library-focus-complete','native-files-03-rows'):
  stage=stages[name];frame=ppm.parse_ppm((cap/stage['capture']).read_bytes());point=g.selection_park_point(frame,serial[:stage['serial_end']],3,shell,receipt,baseline,['a','b','c','d','e','f'],ppm.row_centers);assert point==(408,142);cases.append({'case':'actual root blank toolbar '+name,'accepted':True,'capture_sha256':sha(cap/stage['capture']),'point':point})
 files={name:sha(ROOT/name)for name in inputs.HOST_FILES}
 for name,pin in files.items():path=out/'executed-host-source'/name;path.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(ROOT/name,path);assert sha(path)==pin
 result={'scope':'source-only actual0d306 red/current1f243 pointer-component positive + authenticated real style/park proof; BOTH guests remain FAILED, no selected-row guest positive','cases':cases,'modifier_domains':{'system_key_Ctrl':gate.SYSTEM_CTRL,'browser_pointer_Ctrl':gate.BROWSER_POINTER_CTRL,'park':gate.BROWSER_POINTER_UNMODIFIED},'modifier_source_sha256':gate.MODIFIER_SOURCE_SHA256,'modifier_ABI_header_sha256':gate.MODIFIER_ABI_HEADER_SHA256,'style_source_sha256':geometry.SELECTION_SOURCES,'audit_sha256':sha(source/'postbuild-source-audit.json'),'compiled_provenance_sha256':sha(source/'frontend-compatibility-provenance.json'),'host14_sha256':files,'replay_sha256':sha(Path(__file__))};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()
