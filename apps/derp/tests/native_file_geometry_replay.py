#!/usr/bin/env python3
"""Read-only actual gray-root replay plus owned controlled geometry negatives.

No VM, guest input, source/image alteration or host app API is performed.
"""
import argparse,hashlib,importlib.util,json,shutil
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);return m
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
 parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('capsule',type=Path);parser.add_argument('output',type=Path);args=parser.parse_args();cap=args.capsule.absolute();out=args.output.absolute()
 if cap.resolve()!=cap or out.resolve()!=out or not cap.is_relative_to(ROOT/'artifacts')or not out.is_relative_to(ROOT/'artifacts')or out.exists():raise ValueError('owned actual capsule/fresh ignored output required')
 if sha(cap/'prepared.json')!='e6df1b6eeddf33b03cd688b064a0b7a4631d27f65ac48a73221757f847fec52c':raise ValueError('exact failed native files capsule required')
 geometry=load('readonly_closed_geometry',ROOT/'apps/derp/native_file_geometry.py');shell=load('readonly_closed_shell',ROOT/'scripts/shell_oracle.py');receipt=load('readonly_closed_receipts',ROOT/'apps/derp/native_host_oracle.py');ppm=load('readonly_closed_ppm',ROOT/'tests/desktop-ux/oracle.py');prepared=json.loads((cap/'prepared.json').read_text());checkpoint=json.loads((cap/'native-files-02-root-order-checkpoint.json').read_text());capture=cap/checkpoint['capture']
 if sha(capture)!='280ddb6241f26d5b0755e4287bdf311f419f091e8f1a1bb9c66993769ad0f07d':raise ValueError('actual root capture differs')
 frame=ppm.parse_ppm(capture.read_bytes());serial=(cap/'serial.log').read_text(errors='replace')[:checkpoint['serial_end']];g=geometry.authenticate(ROOT/'artifacts/availability-assets01',ROOT/'artifacts/availability-assets01-manifest.json',Path(prepared['invocation'])/'source');body=g.body(frame,serial,3,shell,receipt);baseline=geometry.background(frame,body)
 try:ppm.focused_bounds(frame)
 except ValueError as error:old_error=str(error)
 else:raise AssertionError('historical blue oracle unexpectedly accepts gray root')
 assert g.normal(frame,serial,3,shell,receipt,baseline,6,ppm.row_centers)
 # Execute the current native_host loaded function and real Driver against the
 # exact failed row capture/metadata, not a substitute geometry-only lambda.
 import ast
 gate=load('readonly_current_gate',ROOT/'apps/derp/native_file_gate.py');native=load('readonly_current_native',ROOT/'apps/derp/native_oracle.py');platform=load('readonly_current_platform',ROOT/'apps/derp/native_platform.py');tree=ast.parse((ROOT/'apps/derp/native_host.py').read_text());loaded=[node for node in ast.walk(tree)if isinstance(node,ast.FunctionDef)and node.name=='loaded'];assert len(loaded)==1
 env={'platform':platform,'shell':shell,'receipt':receipt,'files':gate,'file_geometry':g};exec(compile(ast.Module(body=loaded,type_ignores=[]),'native_host.py','exec'),env)
 metadata=json.loads((cap/'capture-metadata.json').read_text());stages=json.loads((cap/'stages.json').read_text());failed='native-files-03-rows-060.ppm';current=ppm.parse_ppm((cap/failed).read_bytes());current_serial=(cap/'serial.log').read_text(errors='replace');driver=gate.Driver({'loaded':env['loaded'],'geometry':g,'shell':shell,'receipt':receipt,'native':native,'rows':ppm.row_centers,'observation':metadata[failed],'last_completed':{}});driver.observed_after[3]=metadata[stages['native-files-01-root-listing-ready']['capture']]['finished_ns'];driver.backgrounds[3]=baseline
 assert driver.observed_rows(current,current_serial,3,6)
 out.mkdir(parents=True);rows=[{'case':'actual-gray-root','accepted':True,'body':list(body),'rows':ppm.row_centers(frame,body),'old_error':old_error,'actual_native_host_loaded_and_driver_observed_rows':True,'failed_capture':failed,'failed_capture_metadata':metadata[failed]}]
 visible=receipt._latest_overlay(frame,serial,shell)[1]
 def proof(kind,view,regions,pixels):
  value,count=shell.fingerprint(pixels,1024,768,regions);return f'shell-{kind} view={view} source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions!r}\n'
 def records(pixels,body_regions=geometry.BODY_REGIONS,regions=visible,interactive=None):
  regions=list(regions);interactive=regions if interactive is None else interactive
  return serial+proof('body',3,body_regions,pixels)+f'shell-regions count={len(interactive)}\n'+''.join(f'shell-region x={x} y={y} width={w} height={h}\n'for x,y,w,h in interactive)+proof('overlay',2,regions,pixels)
 def paint(pixels,rect,color):
  x,y,w,h=rect
  for y in range(y,y+h):pixels[(y*1024+x)*3:(y*1024+x+w)*3]=bytes(color)*w
 def reject(name,current,trace,*,view=3,normal=False):
  case=out/name;case.mkdir();(case/'frame.ppm').write_bytes(f'P6\n{current[0]} {current[1]}\n255\n'.encode()+current[2]);(case/'serial.txt').write_text(trace)
  try:value=g.normal(current,trace,view,shell,receipt,baseline,6,ppm.row_centers)if normal else g.body(current,trace,view,shell,receipt)
  except ValueError as error:rows.append({'case':name,'accepted':False,'error':str(error)});return
  if value:raise AssertionError('invalid geometry accepted: '+name)
  rows.append({'case':name,'accepted':False,'error':'normal listing/background rejected'})
 reject('wrong-target',frame,serial,view=4)
 for name,color in [('unfocused',(40,40,40)),('wrong-theme',(55,122,190))]:
  pixels=bytearray(frame[2]);x,y,w,h=geometry.TITLE
  for py in range(y+1,y+h-1):
   for px in range(x+1,x+w-1):
    offset=(py*1024+px)*3
    if pixels[offset:offset+3]==bytes((233,233,233)):pixels[offset:offset+3]=bytes(color)
  reject(name,(1024,768,bytes(pixels)),records(pixels))
 pixels=bytearray(frame[2]);second=(100,630,300,36);paint(pixels,second,(134,134,134));paint(pixels,(101,631,298,34),(233,233,233));paint(pixels,(120,640,10,10),(24,24,24));reject('ambiguous-focused-chrome',(1024,768,bytes(pixels)),records(pixels,regions=visible+[second]))
 reject('occluded-title',frame,records(frame[2],regions=[r for r in visible if r!=geometry.TITLE]+[(48,88,720,18)]))
 reject('occluded-body',frame,records(frame[2],body_regions=[(48,124,700,472),(48,596,700,12)]))
 reject('missing-resize',frame,records(frame[2],regions=[r for r in visible if r!=geometry.HANDLE]))
 reject('clipped-output',(1000,768,ppm.region_bytes(frame,(0,0,1000,768))),serial)
 blank=bytes((24,24,24))*1024*768;reject('blank',(1024,768,blank),records(blank))
 pixels=bytearray(frame[2]);paint(pixels,(48,124,720,472),(22,22,22));reject('current-modal',(1024,768,bytes(pixels)),records(pixels),normal=True)
 pixels=bytearray(frame[2]);paint(pixels,(48,124,4,4),(99,0,0));reject('stale-body',frame,serial+proof('body',3,geometry.BODY_REGIONS,pixels))
 pixels=bytearray(frame[2]);paint(pixels,(0,0,4,4),(99,0,0));reject('stale-overlay',frame,serial+proof('overlay',2,visible,pixels))
 reject('wrong-interactive-ownership',frame,records(frame[2],interactive=[r for r in visible if r!=geometry.HANDLE]))
 try:geometry.Geometry('0'*64)
 except ValueError as error:rows.append({'case':'wrong-profile','accepted':False,'error':str(error)})
 else:raise AssertionError('wrong profile accepted')
 bad=out/'wrong-ui-assets';shutil.copytree(ROOT/'artifacts/availability-assets01',bad);entry=bad/'index.html';entry.chmod(0o600);entry.write_bytes(entry.read_bytes()+b'wrong')
 try:geometry.authenticate(bad,ROOT/'artifacts/availability-assets01-manifest.json',Path(prepared['invocation'])/'source')
 except ValueError as error:rows.append({'case':'wrong-asset-hash','accepted':False,'error':str(error)})
 else:raise AssertionError('changed profile assets accepted')
 admission=load('readonly_host_source_pins',ROOT/'apps/derp/native_host_inputs.py');host_sources={name:sha(ROOT/name)for name in admission.HOST_FILES}
 (out/'executed-host-source').mkdir()
 for name,pin in host_sources.items():
  copied=out/'executed-host-source'/name;copied.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(ROOT/name,copied);assert sha(copied)==pin
 record={'host_source_sha256':host_sources,'scope':'actual immutable root replay + controlled capture/proof mutants; no guest or runtime file-operation acceptance','prepared_sha256':sha(cap/'prepared.json'),'actual_capture_sha256':sha(capture),'geometry_helper_sha256':sha(Path(geometry.__file__)),'current_driver_sha256':sha(ROOT/'apps/derp/native_file_gate.py'),'current_harness_sha256':sha(ROOT/'apps/derp/native_host.py'),'replay_sha256':sha(Path(__file__)),'profile_manifest_sha256':geometry.UI_MANIFEST,'cases':rows,'original_capture_unchanged':sha(capture)==checkpoint['sha256']};(out/'result.json').write_text(json.dumps(record,indent=2)+'\n');print(json.dumps(record,indent=2))
if __name__=='__main__':main()
