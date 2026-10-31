#!/usr/bin/env python3
"""Classify a retained failed guest; no VM, server or image mutation."""
import argparse,hashlib,importlib.util,json
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
oracle=load('strict_native_popup',ROOT/'apps/derp/native_host_oracle.py')
def main():
    p=argparse.ArgumentParser();p.add_argument('capsule',type=Path);p.add_argument('output',type=Path);a=p.parse_args();capsule=a.capsule.resolve();out=a.output.resolve()
    if not capsule.is_relative_to(ROOT/'artifacts')or not out.is_relative_to(ROOT/'artifacts')or out.exists():raise ValueError('owned retained capsule and fresh ignored output required')
    executed=capsule/'executed-helpers';shell_path=executed/'scripts/shell_oracle.py';ppm_path=executed/'tests/desktop-ux/oracle.py';manifest=json.loads((executed/'manifest.json').read_text())['files']
    for name in ('scripts/shell_oracle.py','tests/desktop-ux/oracle.py'):
        if hashlib.sha256((executed/name).read_bytes()).hexdigest()!=manifest[name]:raise ValueError('executed helper changed')
    shell=load('executed_shell_popup',shell_path);ppm=load('executed_ppm_popup',ppm_path);serial=(capsule/'serial.log').read_text(errors='replace');stages=json.loads((capsule/'stages.json').read_text());rows={}
    for name,kind,anchor_stage in [('server-before','server','primary'),('native-selection','server','primary'),('native-selected-dismissed',None,'native-selection'),('launcher','launcher','native-selected-dismissed')]:
        stage=stages[name];frame_path=capsule/stage['capture'];frame=ppm.parse_ppm(frame_path.read_bytes());checked=serial[:stage['serial_end']];after=stages[anchor_stage]['serial_end'];overlay_after=stages['server-before']['serial_end']if name=='native-selection'else None
        rows[name]={'frame_sha256':hashlib.sha256(frame_path.read_bytes()).hexdigest(),'serial_end':stage['serial_end'],'anchor':after,'generic_historical_popup':shell.match_overlay(*frame,checked,popup=True),'strict_expected':oracle.popup_ready(frame,checked,kind,after,shell,overlay_after=overlay_after)}
    assert rows['server-before']['strict_expected']and rows['native-selection']['strict_expected'],rows
    assert rows['launcher']['generic_historical_popup']and not rows['launcher']['strict_expected'],rows
    assert not rows['native-selected-dismissed']['strict_expected'],rows
    # Native publication occurs only after the incorrectly accepted launcher
    # stage and before the later actual popup proof. No OS mismatch is inferred.
    tail=serial[stages['launcher']['serial_end']:];primary=tail.index('window: Some(WindowId(NodeId(3))), kind: 2, x: 148, y: 202');publish=tail.index('shell-region x=14 y=53 width=340 height=594');assert primary<publish
    result={'passed':True,'classification':'historical Server popup accepted before queued Escape/Launcher completion','stages':rows,'pointer_routed_primary_before_launcher_publication':True,'os_defect_established':False,'native_hosting_acceptance':False,'serial_sha256':hashlib.sha256((capsule/'serial.log').read_bytes()).hexdigest(),'classifier_sha256':hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),'strict_oracle_sha256':hashlib.sha256((ROOT/'apps/derp/native_host_oracle.py').read_bytes()).hexdigest()}
    out.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()
