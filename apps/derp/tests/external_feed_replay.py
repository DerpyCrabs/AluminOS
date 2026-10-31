#!/usr/bin/env python3
"""Read-only replay of the pinned passed external selector receipt, no new guest."""
import argparse,hashlib,importlib.util,json,re
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
RESULT_SHA='9c2ce1bac93fe12d95f7daef0f043b492061f0903e1d13d42d205563d5e294b2'
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
oracle=load('external_server_oracle',ROOT/'tests/shell-workspace/server_oracle.py');shell=load('external_shell_pixels',ROOT/'scripts/shell_oracle.py');ppm=load('external_ppm',ROOT/'tests/desktop-ux/oracle.py')
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('input',type=Path);p.add_argument('output',type=Path);a=p.parse_args();source=a.input.resolve();out=a.output.resolve()
    if not source.is_relative_to(ROOT/'artifacts')or not out.is_relative_to(ROOT/'artifacts')or out.exists():raise ValueError('owned copied input and fresh ignored output required')
    qualification=json.loads((source/'qualification.json').read_text());result=json.loads((source/'result.json').read_text());assert sha(source/'result.json')==RESULT_SHA;assert qualification['passed']and result['positive_external_connection']and result['qemu_exit']==qualification['owned_backend_exit']==0
    names=('result.json','serial.log','fixture.log','server-feed-connected-snapshot-1.ppm','server-real-library-3.ppm')
    for name in names:assert sha(source/name)==qualification['evidence_sha256'][name],name
    serial=(source/'serial.log').read_text();requests=(source/'fixture.log').read_text();assert oracle.connected_feed(serial,requests,3)
    library=ppm.parse_ppm((source/'server-real-library-3.ppm').read_bytes());popup=ppm.parse_ppm((source/'server-feed-connected-snapshot-1.ppm').read_bytes());assert shell.match_body(*library,serial,view=3)and shell.match_overlay(*library,serial);assert shell.match_body(*popup,serial,view=3)and shell.match_overlay(*popup,serial,popup=True)
    width,height,pixels=popup;green=sum(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])==(47,158,68)for y in range(105,160)for x in range(674,700));assert green>=20
    mutations=[(serial.replace('epoch=2 kind=2','epoch=3 kind=2'),requests,3),(serial.replace('epoch=2 kind=2','epoch=1 kind=2'),requests,3),(serial.replace('channel=1 epoch=2 kind=2','channel=2 epoch=2 kind=2'),requests,3),(serial.replace('kind=2','kind=1'),requests,3),(serial.replace('epoch=3 kind=0','epoch=0 kind=0'),requests,3),(serial.replace('subscription=2','subscription=0'),requests,3),(serial.replace('ready view=3','ready view=4'),requests,3),(serial.replace('producer=1','producer=0'),requests,3),(serial+'derp-feed delivery view=3 status=8 quarantined\n',requests,3),(serial,'',3),(serial,requests+'DERP GET /api/events/stream status=200\n',3),(serial,requests.replace('/api/events/stream status=200','/api/events/stream status=2000'),3),(serial,requests,4)]
    for index,(text,http,view)in enumerate(mutations):assert not oracle.connected_feed(text,http,view),index
    record={'passed':True,'cases':1+len(mutations),'source_result_sha256':RESULT_SHA,'qualified_files':{name:sha(source/name)for name in names},'qualification_sha256':sha(source/'qualification.json'),'producer_lease':3,'consumer_subscription':2,'actual_library_body_overlay':True,'actual_connected_popup_green_pixels':green,'new_guest_started':False,'new_external_acceptance':False,'native_hosting_acceptance':False,'oracle_sha256':sha(ROOT/'tests/shell-workspace/server_oracle.py')};out.write_text(json.dumps(record,indent=2)+'\n');print(json.dumps(record,indent=2))
if __name__=='__main__':main()
