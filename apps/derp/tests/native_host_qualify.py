#!/usr/bin/env python3
"""Qualify one completed native Library workflow from immutable guest evidence.

Uses the EXECUTED helpers, exact local callback receipts and inspected captures.
No VM, browser script, backend or image mutation occurs. Broader backend/audio,
stability, append and default-candidate claims remain explicitly false.
"""
import argparse,hashlib,importlib.util,json,re
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
def child(root,name):
    relative=Path(name)
    if relative.is_absolute()or '..'in relative.parts:raise ValueError('escaping evidence path')
    path=root/relative
    if path.is_symlink()or not path.is_file():raise ValueError('regular evidence required')
    return path

def main():
    p=argparse.ArgumentParser();p.add_argument('capsule',type=Path);p.add_argument('output',type=Path);p.add_argument('--prepared-sha256',required=True);a=p.parse_args();out=a.output.resolve();capsule=a.capsule.resolve()
    if not capsule.is_relative_to(ROOT/'artifacts')or not out.is_relative_to(ROOT/'artifacts')or out.exists():raise ValueError('owned capsule and fresh ignored output required')
    assert sha(capsule/'prepared.json')==a.prepared_sha256
    prepared=json.loads((capsule/'prepared.json').read_text());result=json.loads((capsule/'result.json').read_text());stages=result['stages'];actions=json.loads((capsule/'actions.json').read_text());manual=json.loads((capsule/'manual-review.json').read_text());serial=(capsule/'serial.log').read_text(errors='replace');http=(capsule/'fixture.log').read_text(errors='replace')
    assert result['qemu_exit']==0 and result['outside_app_api_requests']==0 and len(stages)==17
    for field in ('native_library','native_feed_connected','native_save_receipt','native_reopen','native_image'):assert result[field]is True,field
    assert manual['reviewed']and manual['exact_replacement_content_verified'];assert manual['original_text']=='Derp ARM acceptance document';assert manual['saved_text']==manual['reopened_text']=='native saved 71';assert manual['selected_server']=='In AluminOS'and manual['connected_green']
    assert (capsule/'run.claim').is_file();assert json.loads((capsule/'run.claim').read_text())['prepared_sha256']==a.prepared_sha256
    for name,digest in prepared['image'].items():
        if name!='boot-time':assert sha(child(capsule/'fat',name))==digest,name
    executed=capsule/'executed-helpers';helper_manifest=json.loads((executed/'manifest.json').read_text())['files']
    for name,digest in helper_manifest.items():assert sha(child(executed,name))==digest,name
    oracle=load('executed_native_receipts',executed/'apps/derp/native_host_oracle.py');shell=load('executed_native_shell',executed/'scripts/shell_oracle.py');native=load('executed_native_app',executed/'apps/derp/native_oracle.py');image=load('executed_native_image',executed/'apps/derp/image_oracle.py');ppm=load('executed_native_ppm',executed/'tests/desktop-ux/oracle.py')
    captures={name:ppm.parse_ppm(child(capsule,stage['capture']).read_bytes())for name,stage in stages.items()}
    for name,entry in manual['captures'].items():assert entry['path']==stages[name]['capture']and sha(child(capsule,entry['path']))==entry['sha256'],name
    for name,kind,anchor,overlay in [('server-before','server','server-open',None),('native-selection','server','server-open','select-in-os'),('launcher','launcher','launcher-open',None),('native-connected','server','connected-server-open',None)]:
        checked=serial[:stages[name]['serial_end']];assert oracle.popup_ready(captures[name],checked,kind,actions[anchor],shell,overlay_after=actions[overlay]if overlay else None),name
    for name,view in [('primary',1),('native-selected-dismissed',1),('native-library',3),('native-feed',3),('library-before-text',3),('native-text',4),('native-saved',4),('retired-4',3),('native-reopened',5),('retired-5',3),('library-before-image',3),('native-image',6),('retired-6',3)]:
        checked=serial[:stages[name]['serial_end']];frame=captures[name];assert shell.match_body(*frame,checked,view=view)and oracle.popup_ready(frame,checked,None,0,shell),name
    assert native.text_content_rendered(*captures['native-text'])
    def receipt(name,method,path,after=0):
        value=oracle.response(serial[:stages[name]['serial_end']],method,path,after=after);assert value,(name,method,path);return value
    config=receipt('native-library','GET','/api/config');listed=receipt('native-library','GET','/api/files?virtual_browser=true&dir=&offset=0');before=receipt('native-text','GET','/api/files/text?path=arm-notes.txt');saved=receipt('native-saved','POST','/api/files/edit',stages['native-text']['serial_end']);reopened=receipt('native-reopened','GET','/api/files/text?path=arm-notes.txt',stages['retired-4']['serial_end']);media=receipt('native-image','GET','/api/media/arm-colors.png')
    assert len({value['generation']for value in (config,listed,before,saved,reopened,media)})==1
    assert saved['cpp']==result['save_receipt']['cpp']and reopened['cpp']!=before['cpp']and reopened['key']!=before['key']
    assert oracle.feed(serial[:stages['native-connected']['serial_end']],3);width,height,pixels=captures['native-connected'];green=sum(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])==(47,158,68)for y in range(105,160)for x in range(674,700));assert green>=20
    expected=[(17,0,1),(65,97,1),(65,97,0),(17,0,0)]
    for character in 'native saved 71':key=ord(character.upper());label=ord(character);expected.extend([(key,label,1),(key,label,0)])
    expected.extend([(17,0,1),(83,115,1),(83,115,0),(17,0,0)])
    typed=serial[stages['native-text']['serial_end']:stages['native-saved']['serial_end']];transitions=re.findall(r'Shell input adopted view=4 token=(\d+) key=(\d+) label=(\d+) down=(\d+)(?=\r?\n|$)',typed);assert [tuple(map(int,row[1:]))for row in transitions]==expected
    for token,*_ in transitions:assert len(re.findall(rf'Shell input completed view=4 token={token} status=0(?=\r?\n|$)',typed))==1
    assert native.reopen_identity(serial,4)==tuple(result['reopen_identity'])==(3,5)
    for view in (4,5,6):assert oracle.retired(serial,view)
    def glyph(frame):
        width,height,pixels=frame;return b''.join(pixels[(y*width+60)*3:(y*width+350)*3]for y in range(176,198))
    saved_blur=ppm.parse_ppm((capsule/'saved-before-close.ppm').read_bytes());assert glyph(saved_blur)==glyph(captures['native-reopened'])and glyph(saved_blur)!=glyph(captures['native-text'])
    checked=serial[:stages['native-image']['serial_end']];region=native.body_region_bounds(next(r for v,_,_,_,r in reversed(shell.proofs(checked))if v==6));quadrants=image.quadrants(*captures['native-image'],region);assert quadrants
    assert oracle.no_external_api(http);assert not ppm.CRASH.search(serial)
    assert not re.search(r'\bAluminOS-(?:gc|vm)-invalid-root\b|GCROOT[^\n]*invalid|invalid root',serial,re.I)
    assert json.loads((capsule/'kvm.json').read_text())=={'enabled':True,'present':True}
    remaining=[]
    for proc in Path('/proc').iterdir():
        if not proc.name.isdigit():continue
        try:args=(proc/'cmdline').read_bytes().split(b'\0')
        except OSError:continue
        if args and(args[0].endswith(b'qemu-system-aarch64')or any(arg.endswith(b'/fixture.py')for arg in args))and any(str(capsule).encode()in arg for arg in args):remaining.append(int(proc.name))
    assert remaining==[],remaining
    names=['prepared.json','result.json','stages.json','actions.json','manual-review.json','serial.log','fixture.log','qmp.jsonl','run.claim','run-inputs.json','executed-harness.py','executed-helpers/manifest.json','saved-before-close.ppm',*[stage['capture']for stage in stages.values()]]
    qualification={'passed':True,'scope':'native Library physical list/text replacement/save/full-retire/cold-reopen/PNG workflow','stages':len(stages),'physical_text_transitions':len(transitions),'exact_replacement_content_verified':True,'local_callback_receipts':{'config':config,'list':listed,'read':before,'save':saved,'cold_read':reopened,'media':media},'connected_green_pixels':green,'same_app_fresh_view':[3,5],'retired_views':[4,5,6],'outside_app_api_requests':0,'owned_processes_remaining':remaining,'qemu_exit':0,'kernel_sha256':prepared['kernel_sha256'],'candidate_sha256':prepared['candidate_sha256'],'evidence_sha256':{name:sha(child(capsule,name))for name in names},'qualifier_sha256':sha(Path(__file__)),'full_backend_parity':False,'audio_acceptance':False,'append_acceptance':False,'gc_stability_acceptance':False,'default_promotion':False}
    out.write_text(json.dumps(qualification,indent=2)+'\n');print(json.dumps({key:value for key,value in qualification.items()if key!='evidence_sha256'},indent=2))
if __name__=='__main__':main()
