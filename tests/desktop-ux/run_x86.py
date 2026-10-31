#!/usr/bin/env python3
"""Reproduce one authenticated headless x86 UX baseline on mind."""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import struct
import subprocess
import sys
import time
sys.dont_write_bytecode=True
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE))
import x86
from metrics import Sampler

ROOT=HERE.parents[1]
# Final source-only checker fixes have host control coverage. Guest evidence
# remains the separately archived freeze04 helpers; these pins have not run a guest.
FLOW_SHA='baa6fdce4876f515e3ea97c5eec9627b554084ac6bb558bff99e98a698ade991'
ORACLE_SHA='34c4e95041916795bd9b0353ffef2ce40323aae297aa54e6710741990778410e'
DISPLAY_SHA='3c51cb5e7d6d64cd00f6a3c13a926400fa9402dc5a79b01e0ec8e682374b709e'


def authenticate(image):
    manifest=json.loads((image/'local-desktop-original-manifest.json').read_text())
    if x86._provision.sha(image/'source-manifest.json')!=manifest['source_manifest_sha256']:
        raise ValueError('image source manifest mismatch')
    actual={str(p.relative_to(image/'fat')) for p in (image/'fat').rglob('*') if p.is_file()}
    if actual!=set(manifest['files']):raise ValueError('FAT manifest file set mismatch')
    for name,row in manifest['files'].items():
        path=image/'fat'/name
        if Path(name).is_absolute() or '..' in Path(name).parts or path.is_symlink():raise ValueError('FAT path escape')
        if x86._provision.sha(path)!=row['sha256'] or path.stat().st_size!=row['bytes']:raise ValueError('FAT bytes mismatch: '+name)
    for name in ('https-root.der','https-nonce'):
        if (image/'https'/name).read_bytes()!=(image/'fat'/name).read_bytes():raise ValueError('TLS/image identity mismatch')
    return manifest


def run(args):
    x86.require_mind_lane()
    image,fixture,output,bundle=(Path(p).resolve() for p in (args.image,args.fixture,args.output,args.bundle))
    if not output.is_relative_to(ROOT/'target'):raise ValueError('owned ignored output required')
    manifest=authenticate(image)
    for name,expected in (('flow.py',FLOW_SHA),('oracle.py',ORACLE_SHA),('display.py',DISPLAY_SHA)):
        if x86._provision.sha(HERE/name)!=expected:raise ValueError('shared approved helper changed: '+name)
    import flow,display
    prepared=json.loads((fixture/'inputs.json').read_text())
    if prepared['origin']!='http://127.0.0.1:32500' or Path(prepared['cwd']).resolve()!=fixture:
        raise ValueError('explicit dedicated backend fixture required')
    if x86._provision.sha(fixture/'backend')!=prepared['backend']['sha256']:raise ValueError('backend changed')
    for name,digest in prepared['frontend'].items():
        if x86._provision.sha(fixture/'dist/client'/name)!=digest:raise ValueError('frontend changed: '+name)
    for port in (32500,18444):
        with socket.socket() as check:check.bind(('127.0.0.1',port))
    output.mkdir(parents=True,exist_ok=False)
    executed=output/'executed';executed.mkdir()
    helpers=[HERE/name for name in ('run_x86.py','x86.py','provision_x86.py','flow.py','oracle.py','metrics.py','display.py')]
    helpers += [ROOT/'xtask/https_fixture.py',ROOT/'tests/desktop-media/audio_oracle.py',ROOT/'apps/derp/image_oracle.py',ROOT/'apps/derp/prepare_media.py']
    for helper in helpers:shutil.copyfile(helper,executed/helper.name)
    x86.record(executed/'manifest.json',{helper.name:x86._provision.sha(helper) for helper in helpers})
    shutil.copytree(image/'fat',output/'fat');shutil.copytree(image/'https',output/'https')
    old=int.from_bytes((output/'fat/boot-time').read_bytes(),'little');fresh=int(time.time())
    (output/'fat/boot-time').chmod(0o600);(output/'fat/boot-time').write_bytes(struct.pack('<Q',fresh));(output/'fat/boot-time').chmod(0o444)
    for name,row in manifest['files'].items():
        if name!='boot-time' and x86._provision.sha(output/'fat'/name)!=row['sha256']:raise ValueError('owned FAT copy changed')
    x86.record(output/'inputs.json',{'image':str(image),'manifest':manifest,'fixture':str(fixture),
        'fixture_inputs_sha256':x86._provision.sha(fixture/'inputs.json'),'source_difference':
        'One ARM-only Active accessor correction after x86 build; inactive for x86; no x86 rebuild',
        'clock':{'original':old,'fresh':fresh,'only_changed_fat_file':'boot-time'},
        'ports':{'backend':'127.0.0.1:32500','TLS':'127.0.0.1:18444','display':'owned Unix sockets only'},
        'helpers':{name:x86._provision.sha(HERE/name) for name in ('run_x86.py','x86.py','flow.py','oracle.py','metrics.py','display.py')},
        'stages':args.stages,'gateway_sha256':x86._provision.sha(ROOT/'xtask/https_fixture.py')})
    children=[];streams=[];session=None;result=None
    runtime=output/'runtime';runtime.mkdir(mode=0o700);env=x86.environment(runtime)
    for key in list(env):
        if key.startswith('ALUMINOS_'):env.pop(key)
    env['ALUMINOS_APP_SERVER']='http://127.0.0.1:32500'
    def spawn(name,argv,cwd):
        stream=(output/(name+'.log')).open('wb');streams.append(stream)
        child=subprocess.Popen(argv,cwd=cwd,env=env,stdout=stream,stderr=subprocess.STDOUT,start_new_session=True)
        children.append((name,child));x86.record(output/(name+'-process.json'),{'pid':child.pid,'argv':argv,'cwd':str(cwd),
            'start_ticks':Path(f'/proc/{child.pid}/stat').read_text().split()[21]})
        return child
    try:
        backend=spawn('backend',prepared['command'],fixture)
        deadline=time.monotonic()+20
        while True:
            try:
                connection=http.client.HTTPConnection('127.0.0.1',32500,timeout=1)
                connection.request('GET','/api/config');response=connection.getresponse();response.read();connection.close()
                if response.status==200:break
            except OSError:pass
            if backend.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned backend startup failed')
            time.sleep(.1)
        gateway=spawn('gateway',['python3','-B',str(ROOT/'xtask/https_fixture.py'),'serve_desktop_client',str(output/'https')],output)
        trust=ssl.create_default_context(cafile=str(output/'https/ca.pem'));deadline=time.monotonic()+15
        while True:
            try:
                with socket.create_connection(('127.0.0.1',18444),timeout=1) as raw:
                    with trust.wrap_socket(raw,server_hostname='aluminos.test'):pass
                break
            except OSError:
                if gateway.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned TLS gateway startup failed')
                time.sleep(.1)
        session=x86.Session(bundle,output/'vm',output/'fat',1920,1080,requests_log=output/'gateway.log')
        session.display_peer=display.negotiate(session,1920,1080)
        print(json.dumps({'owned_run':str(output),'qemu_pid':session.process.pid,'flow_output':str(session.run/'flow')}),flush=True)
        tids=[row['thread-id'] for row in session.call('query-cpus-fast')]
        with Sampler(session.process.pid,output/'host-metrics.jsonl',tids,interval=1.0):
            result=flow.run(session,fixture/'library',prepared['origin'],session.run/'flow',args.stages)
        x86.record(output/'result.json',result)
        print(json.dumps({'stages':[(row['stage'],row['status']) for row in result['stages']]}),flush=True)
        return result
    finally:
        if session:session.close()
        cleanup={}
        for name,child in reversed(children):
            if child.poll() is None:
                child.terminate()
                try:child.wait(timeout=10)
                except subprocess.TimeoutExpired:child.kill();child.wait()
            cleanup[name]={'pid':child.pid,'exit_code':child.returncode,'pid_gone':not Path(f'/proc/{child.pid}').exists()}
        for stream in streams:stream.close()
        x86.record(output/'owned-cleanup.json',cleanup)


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('image','fixture','output','bundle'):parser.add_argument('--'+name,type=Path,required=True)
    parser.add_argument('--stages',help='affected subset; initial and cleanup always run')
    args=parser.parse_args();run(args)
