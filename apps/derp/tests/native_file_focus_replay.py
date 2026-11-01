#!/usr/bin/env python3
"""Audit every retained baseline/dismissal stage, without guest input or a VM."""
import ast,hashlib,importlib.util,json,shutil
from pathlib import Path
import argparse
ROOT=Path(__file__).resolve().parents[3]
def sha(p):return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def load(n,p):
 s=importlib.util.spec_from_file_location(n,p);m=importlib.util.module_from_spec(s);s.loader.exec_module(m);return m
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('old_capsule',type=Path);p.add_argument('host_capsule',type=Path);p.add_argument('output',type=Path);a=p.parse_args();old=a.old_capsule.absolute();new=a.host_capsule.absolute();out=a.output.absolute()
 if any(path.resolve()!=path or not path.is_relative_to(ROOT/'artifacts')for path in (old,new,out))or out.exists():raise ValueError('owned retained capsules and fresh ignored output required')
 assert sha(old/'prepared.json')=='e6df1b6eeddf33b03cd688b064a0b7a4631d27f65ac48a73221757f847fec52c';assert sha(new/'prepared.json')=='f02da03a06618e28f3d5838f81de82db90602b79a98e519934e15fe5f86b4dc3'
 geometry=load('focus_audit_geometry',ROOT/'apps/derp/native_file_geometry.py');gate=load('focus_audit_gate',ROOT/'apps/derp/native_file_gate.py');receipt=load('focus_audit_receipts',ROOT/'apps/derp/native_host_oracle.py');shell=load('focus_audit_shell',ROOT/'scripts/shell_oracle.py');ppm=load('focus_audit_ppm',ROOT/'tests/desktop-ux/oracle.py');platform=load('focus_audit_platform',ROOT/'apps/derp/native_platform.py');inputs=load('focus_audit_inputs',ROOT/'apps/derp/native_host_inputs.py');inv=Path(json.loads((new/'prepared.json').read_text())['invocation']);g=geometry.authenticate(ROOT/'artifacts/availability-assets01',ROOT/'artifacts/availability-assets01-manifest.json',inv/'source');out.mkdir(parents=True);rows=[]
 tree=ast.parse((ROOT/'apps/derp/native_host.py').read_text());loaded=[node for node in ast.walk(tree)if isinstance(node,ast.FunctionDef)and node.name=='loaded'];assert len(loaded)==1;env={'platform':platform,'shell':shell,'receipt':receipt,'files':gate,'file_geometry':g};exec(compile(ast.Module(body=loaded,type_ignores=[]),'actual-native_host-loaded','exec'),env)
 old_loaded_path=old/'executed-helpers/apps/derp/native_host.py';old_tree=ast.parse(old_loaded_path.read_text());old_loaded=[node for node in ast.walk(old_tree)if isinstance(node,ast.FunctionDef)and node.name=='loaded'];assert len(old_loaded)==1;old_env={'platform':platform,'shell':shell,'receipt':receipt,'workflow':{'workflow':'files'},'files':gate};exec(compile(ast.Module(body=old_loaded,type_ignores=[]),'retained-original-native_host-loaded','exec'),old_env)
 roles={'primary':1,'native-selected-dismissed':1,'native-library':3,'native-feed':3,'library-before-text':3,'native-text':4,'native-saved':4,'retired-4':3,'native-reopened':5,'retired-5':3,'native-files-01-root-listing-ready':3}
 popups={'server-before':('server','server-open',None),'native-selection':('server','server-open','select-in-os'),'launcher':('launcher','launcher-open',None),'native-connected':('server','connected-server-open',None)}
 for label,cap in [('original-e6',old),('corrected-f02',new)]:
  stages=json.loads((cap/'stages.json').read_text());serial=(cap/'serial.log').read_text(errors='replace');actions=json.loads((cap/'actions.json').read_text());base_frame=ppm.parse_ppm((cap/stages['native-library']['capture']).read_bytes());baseline=geometry.background(base_frame,geometry.BODY)
  for name,stage in stages.items():
   frame=ppm.parse_ppm((cap/stage['capture']).read_bytes());trace=serial[:stage['serial_end']];record={'capsule':label,'stage':name,'capture':stage['capture'],'sha256':sha(cap/stage['capture'])}
   if name in popups:
    kind,anchor,overlay=popups[name];record.update(purpose='owned shell popup, no app row action',ownership=receipt.popup_ready(frame,trace,kind,actions[anchor],shell,overlay_after=actions[overlay]if overlay else None));assert record['ownership']
   else:
    assert name in roles,name;view=roles[name];record['view']=view
    if view==1:record.update(purpose='primary survival/Shell action path unchanged',loaded=env['loaded'](frame,trace,view));assert record['loaded']
    else:
     try:record['focused_body']=g.body(frame,trace,view,shell,receipt);record['focused']=True
     except ValueError as error:record.update(focused=False,focused_error=str(error))
     try:record['inactive_focus_point']=g.inactive_library_focus_point(frame,trace,view,shell,receipt,baseline);record['prefocus']=True
     except ValueError as error:record.update(prefocus=False,prefocus_error=str(error))
     if name=='library-before-text':
      record['old_pre_wait']=old_env['loaded'](frame,trace,view);record['new_focused_wait']=env['loaded'](frame,trace,view);record['normal_before_action']=g.normal(frame,trace,view,shell,receipt,baseline,6,ppm.row_centers);assert record['old_pre_wait']and not record['new_focused_wait']and record['prefocus']and not record['focused']and not record['normal_before_action']
     else:assert record['focused']and not record['prefocus'],record
   rows.append(record)
  failed_name='native-files-03-rows-060.ppm'if label=='original-e6'else'library-before-text-080.ppm';frame=ppm.parse_ppm((cap/failed_name).read_bytes());record={'capsule':label,'stage':'terminal-rejected-frame','capture':failed_name,'sha256':sha(cap/failed_name)}
  try:record['focused_body']=g.body(frame,serial,3,shell,receipt);record['focused']=True
  except ValueError as error:record.update(focused=False,focused_error=str(error))
  try:record['point']=g.inactive_library_focus_point(frame,serial,3,shell,receipt,baseline);record['prefocus']=True
  except ValueError as error:record.update(prefocus=False,prefocus_error=str(error))
  assert record['focused']==(label=='original-e6')and record['prefocus']==(label=='corrected-f02');rows.append(record)
 # Save the exact current source, not just a commit label for a working diff.
 files={name:sha(ROOT/name)for name in inputs.HOST_FILES}
 for name,pin in files.items():path=out/'executed-host-source'/name;path.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(ROOT/name,path);assert sha(path)==pin
 result={'scope':'read-only all retained baseline/pre-focus/dismissal transitions; no new focus action executed','cases':rows,'audited_stage_captures':sum(row['stage']!='terminal-rejected-frame'for row in rows),'current_host_source_sha256':files,'retained_old_loaded_sha256':sha(old_loaded_path),'replay_sha256':sha(Path(__file__)),'finding':'only post-Server baseline requires planned inactive-to-focused phase; normal/reopen/close fallback captures remain focused','old_original_raw_preserved':True,'new_host_raw_preserved':True};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()
