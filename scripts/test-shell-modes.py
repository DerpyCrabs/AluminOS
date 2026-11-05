#!/usr/bin/env python3
"""Actual shell modes, suspension recovery and native title close on ARM/x86."""
import sys
sys.dont_write_bytecode = True
import argparse
import struct
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import time
import shell_replay
from shell_oracle import match_body, match_overlay

root = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('mode', root/'scripts/test-gpu-mode.py')
mode = importlib.util.module_from_spec(spec); spec.loader.exec_module(mode)

def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
geometry=load('browser_modes',root/'tests/shell-replay/mode_oracle.py')
suspension=load('browser_suspension',root/'tests/shell-layout/suspension_oracle.py')
nav=load('browser_mode_retirement',root/'tests/shell-navigation/oracle.py')


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('boot',type=Path);parser.add_argument('output',type=Path)
    parser.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64')
    parser.add_argument('--mind-kvm-bundle',type=Path,help='explicit authenticated mind bundle; boot is a packaged build-only image')
    parser.add_argument('--initial-preference',type=int,nargs=2,metavar=('WIDTH','HEIGHT'),help='verify GPU preferred size before any VNC request (mind only)')
    options=parser.parse_args();boot=options.boot.resolve();out=options.output.resolve()
    if options.initial_preference and not options.mind_kvm_bundle:raise ValueError('initial preference requires mind KVM replay')
    if not any(out.is_relative_to(root/p) for p in ('target', 'artifacts')):
        raise ValueError('ignored output required')
    out.mkdir(parents=True, exist_ok=False)
    shutil.copyfile(__file__,out/'executed-helper.py')
    shutil.copyfile(root/'scripts/shell_replay.py',out/'executed-replay-contract.py')
    shutil.copyfile(root/'tests/shell-replay/mode_oracle.py',out/'executed-mode-oracle.py')
    kvm_args=None
    if options.mind_kvm_bundle:
        if options.target!='x86_64':raise ValueError('mind KVM bundle requires explicit x86 target')
        kvm=load('mind_kvm_modes',root/'tests/x86-platform/kvm_modes.py')
        kvm_args,kvm_env=kvm.prepare(boot,out,options.mind_kvm_bundle,*(options.initial_preference or (1024,768)))
    else:
        clock = (boot/'clock-prelaunch.txt').read_text()
        anchors = re.findall(r'^window-start=(\d+)$', clock, re.M)
        if len(anchors) != 1 or not 0 <= time.time()-int(anchors[0]) <= 285:
            raise ValueError('fresh authenticated launch clock required')
        shutil.copytree(boot/'https', out/'https')
    https = out/'https'
    (https/'ready').unlink(missing_ok=True)
    environment = dict(os.environ, PYTHONDONTWRITEBYTECODE='1')
    if kvm_args is not None:environment=kvm_env
    environment.pop('ALUMINOS_DERP_ORIGIN', None)
    host_fixture=out/'fixture-host.py'
    shutil.copyfile(root/'xtask/https_fixture.py',host_fixture)
    (out/'fixture-source.json').write_text(json.dumps({'source':str(root/'xtask/https_fixture.py'),'sha256':hashlib.sha256(host_fixture.read_bytes()).hexdigest()},indent=2)+'\n')
    fixture = process = None
    try:
        with (out/'fixture.log').open('wb') as log:
            fixture = subprocess.Popen([sys.executable, str(host_fixture), 'serve_browser', str(https)], env=environment, stdout=log, stderr=subprocess.STDOUT)
            deadline = time.monotonic()+5
            while not (https/'ready').exists():
                if fixture.poll() is not None: raise RuntimeError('private fixture exited')
                if time.monotonic()>deadline: raise TimeoutError('private fixture startup')
                time.sleep(.02)
            args = kvm_args or shlex.split((boot/'command.txt').read_text())
            if args[0] == 'cd': args = args[3:]
            while '-qmp' in args:
                index = args.index('-qmp'); del args[index:index+2]
            args = [a for a in args if a != '-S']
            if kvm_args is None:shell_replay.validate(args,options.target)
            for i, arg in enumerate(args):
                if kvm_args is None and 'if=pflash' in arg and 'readonly=on' not in arg:
                    old = arg.split('file=', 1)[1]
                    shell_replay.firmware(boot,out/'VARS.fd',options.target)
                    args[i] = arg.replace(old, str(out/'VARS.fd'))
            with tempfile.TemporaryDirectory(prefix='aluminos-shell-input-') as sockets:
                qmp = Path(sockets)/'qmp';vnc=Path(sockets)/'vnc'
                args += ['-S', '-qmp', f'unix:{qmp},server=on,wait=off','-vnc',f'unix:{vnc}']
                (out/'argv.json').write_text(json.dumps(args, indent=2)+'\n')
                with (out/'serial.log').open('wb') as serial, (out/'stderr.log').open('wb') as error:
                    process = subprocess.Popen(args, stdout=serial, stderr=error, cwd=out)
                    with mode.connect(qmp, process) as peer, (out/'qmp.jsonl').open('w') as transcript:
                        reader = peer.makefile('rb')
                        def receive():
                            value = json.loads(reader.readline()); transcript.write(json.dumps(value)+'\n'); transcript.flush(); return value
                        assert 'QMP' in receive()
                        def call(name, arguments=None):
                            request = {'execute':name,'arguments':arguments or {},'id':name}
                            transcript.write(json.dumps({'send':request})+'\n'); transcript.flush()
                            peer.sendall(json.dumps(request).encode()+b'\n')
                            while True:
                                reply = receive()
                                if reply.get('id') == name:
                                    if 'error' in reply: raise RuntimeError(reply)
                                    return reply['return']
                        def text(): return (out/'serial.log').read_text(errors='replace')
                        def capture(name):
                            path = out/name
                            # Freeze only odd-width diagnostic captures so PNG
                            # provides an independent same-frame exporter proof.
                            paired=kvm_args is not None and current[0]*3%4!=0
                            if paired:call('stop')
                            try:
                                call('screendump', {'filename':str(path)})
                                if paired:call('screendump',{'filename':str(path.with_suffix('.png')),'format':'png'})
                            finally:
                                if paired:call('cont')
                            if kvm_args is not None:
                                raw=path.read_bytes();frame=kvm.scanout(raw)
                                if paired:
                                    with (out/'paired-scanouts.jsonl').open('a') as log:
                                        log.write(json.dumps({'ppm':path.name,'png':path.with_suffix('.png').name,'width':frame[0],'height':frame[1],'raw_sha256':hashlib.sha256(raw).hexdigest(),'rgb_sha256':hashlib.sha256(frame[2]).hexdigest(),'paused':True})+'\n')
                                return frame
                            header = path.read_bytes().split(b'\n',3)
                            assert header[0] == b'P6' and header[2] == b'255'
                            width,height = map(int,header[1].split()); assert len(header[3]) == width*height*3
                            return width,height,header[3]
                        stages={}
                        def wait(name, predicate, seconds=20):
                            deadline = time.monotonic()+seconds; attempt = 0
                            while True:
                                frame = capture(f'{name}-{attempt}.ppm'); attempt += 1
                                if 'TEST FAIL' in text() or 'VERIFICATION FAILED' in text(): raise RuntimeError(text()[-3000:])
                                checked_serial=text()
                                try:value=predicate(frame,checked_serial)
                                except ValueError as error:
                                    with (out/'qualifier-rejections.jsonl').open('a') as rejected:rejected.write(json.dumps({'stage':name,'capture':attempt-1,'error':str(error)})+'\n')
                                    value=False
                                if value:
                                    stages[name]={'capture':f'{name}-{attempt-1}.ppm','serial_end':len(checked_serial)}
                                    (out/'stages.json').write_text(json.dumps(stages,indent=2)+'\n')
                                    return {**value,**stages[name]} if isinstance(value,dict) else frame
                                if time.monotonic()>deadline: raise TimeoutError(name)
                                time.sleep(.15)
                        def pixel(frame, x, y, rgb):
                            width,height,data = frame
                            return 0 <= x < width and 0 <= y < height and tuple(data[(y*width+x)*3:(y*width+x)*3+3]) == rgb
                        current=list(options.initial_preference or (1024,768))
                        def point(x,y):
                            call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':round(x*32767/(current[0]-1))}},{'type':'abs','data':{'axis':'y','value':round(y*32767/(current[1]-1))}}]})
                        def button(down):call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
                        def click(x,y):point(x,y);button(True);button(False)
                        def key(code,down):call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':code}}}]})
                        def tap(code): key(code,True); key(code,False)
                        def chord(modifier,code): key(modifier,True); tap(code); key(modifier,False)
                        editors={}
                        def edit(x,y,view):
                            key=(x,y,view)
                            previous=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+)',text())
                            old=previous[-1] if previous else None
                            start=len(text())
                            click(x,y)
                            deadline=time.monotonic()+10
                            # QMP acceptance is not guest pointer completion. In
                            # particular a cached editor can already match while
                            # the queued click would later collapse Ctrl+A.
                            while not re.search(r'input-dispatch command=ViewPointer .*kind: 1,.*result=Ok\(Completed\)',text()[start:]):
                                if time.monotonic()>deadline:raise TimeoutError('guest pointer release admission')
                                time.sleep(.02)
                            # Physical pacing only; no guest heartbeat/checkpoint.
                            # Covers legacy primary pointer dispatch, which has
                            # no completion token in the unchanged entry ABI.
                            time.sleep(.15)
                            while True:
                                values=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+)',text())
                                last=values[-1] if values else None
                                if last and int(last[0])==view and last[3]=='1' and int(last[1]):
                                    if key in editors and int(last[1])==editors[key]:return
                                    if old is None or old[0]!=last[0] or old[1]!=last[1] or old[3]=='0':
                                        editors[key]=int(last[1]);return
                                if time.monotonic()>deadline:raise TimeoutError(f'actual editor focus {key}')
                                time.sleep(.02)
                        def loaded(frame, serial, view):
                            return match_body(*frame,serial,view=view) and match_overlay(*frame,serial)
                        call('qmp_capabilities')
                        if kvm_args is not None:
                            enabled=call('query-kvm')
                            if enabled!={'enabled':True,'present':True}:raise ValueError('actual enabled mind KVM required')
                            (out/'qmp-preflight.json').write_text(json.dumps({'kvm':enabled,'pci':call('query-pci'),'cpus':call('query-cpus-fast'),'mice':call('query-mice')},indent=2)+'\n')
                        call('cont')
                        wait('panel',lambda f,s:'shell-start status=0' in s and match_overlay(*f,s),60)
                        if options.initial_preference:
                            wait('initial-preference',lambda f,s:f[:2]==tuple(current) and f'Shell viewport view=2 width={current[0]} height={current[1]}' in s)
                        wait('initial-browser',lambda f,s:loaded(f,s,1) and re.search(r'Shell browser document view=1 id=\d+:\d+ complete=true url=https://aluminos\.test/shell-input(?=\r?\n|$)',s) and shell_replay.primary_layout(f,geometry.content(s,f,1)),45)
                        # Copy the real primary address through the sole clipboard.
                        chord('ctrl','l')
                        def selected(frame,serial):
                            states=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',serial)
                            return states and states[-1][0]=='2' and states[-1][3]=='1' and states[-1][4:]==('0','33') and match_overlay(*frame,serial)
                        wait('copy-address',selected);chord('ctrl','c')
                        click(70,20);wait('launcher',lambda f,s:match_overlay(*f,s,popup=True))
                        edit(160,398,2);chord('ctrl','a');chord('ctrl','v');tap('ret')
                        wait('browser3',lambda f,s:'Shell browser startup id=2 view=3 status=0' in s and loaded(f,s,3) and pixel(f,806,132,(180,0,0)),40)
                        edit(160,380,3);tap('r')
                        wait('secondary-edited',lambda f,s:loaded(f,s,3) and pixel(f,806,132,(100,160,60)))
                        result={'target':options.target,'modes':[],'primary_close':False}
                        with mode.connect(vnc,process) as screen:
                            assert mode.exact(screen,12)==b'RFB 003.008\n';screen.sendall(b'RFB 003.008\n')
                            choices=mode.exact(screen,mode.exact(screen,1)[0]);assert 1 in choices
                            screen.sendall(b'\x01');assert mode.exact(screen,4)==b'\0'*4;screen.sendall(b'\x01')
                            header=mode.exact(screen,24);mode.exact(screen,struct.unpack('>I',header[20:])[0]);screen.sendall(struct.pack('>BBHi',2,0,1,-308))
                            def request(width,height):
                                with (out/'mode-requests.jsonl').open('a') as requests:
                                    requests.write(json.dumps({'width':width,'height':height,'monotonic_ns':time.monotonic_ns(),'serial_offset':len(text())})+'\n')
                                screen.sendall(struct.pack('>BBHHBBIHHHHI',251,0,width,height,1,0,0,0,0,width,height,0));current[:]=[width,height]
                            def primary(frame,serial):
                                bounds=geometry.content(serial,frame,1);x,y,w,h=bounds
                                # Primary uses the legacy PageClient, which has
                                # no Shell viewport log. Its fixed-right and
                                # fixed-bottom CSS markers prove actual layout
                                # width/height independently of padded backing.
                                return shell_replay.primary_layout(frame,bounds)
                            modes=[(800,600),(1280,720),(640,480),(1024,768)]
                            if kvm_args is not None:modes.insert(1,(1025,769))
                            for width,height in modes:
                                before=text();request(width,height)
                                checked=wait(f'mode-{width}x{height}',lambda f,s:geometry.frame(before,s[len(before):],f,width,height))
                                result['modes'].append({'output':[width,height],'serial_offset':len(before),**checked})
                                offset=len(text());click(200,20)
                                wait(f'primary-{width}x{height}',lambda f,s:re.search(r'ViewFocus .*NodeId\(3\).*active: true.*Completed',s[offset:]) and primary(f,s))
                                if kvm_args is not None:
                                    bounds=geometry.content(text(),capture(f'primary-{width}x{height}-geometry.ppm'),1)
                                    result['modes'][-1]['primary_content']=bounds
                                    result['modes'][-1]['primary_responsive_width_height']=True
                                offset=len(text());click(420,20)
                                wait(f'secondary-{width}x{height}',lambda f,s:re.search(r'ViewFocus .*NodeId\(15\).*active: true.*Completed',s[offset:]) and geometry.content(s,f,3) and pixel(f,checked['content'][0]+checked['content'][2]-40,checked['content'][1]+24,(100,160,60)))
                                (out/'progress.json').write_text(json.dumps(result,indent=2)+'\n')
                            if kvm_args is not None:
                                # QEMU's VNC UI-info hook maps a zero extent to
                                # disabled scanout. A fresh same-size mode after
                                # reconnect proves the driver observed disable;
                                # an unchanged enabled event returns None.
                                disabled=len(text());request(0,0);time.sleep(.5)
                                before=text();request(1024,768)
                                connected=wait('hardware-reconnect',lambda f,s:geometry.frame(before,s[len(before):],f,1024,768))
                                result['hardware_reconnect']={'disabled_serial_offset':disabled,'reconnect_serial_offset':len(before),**connected}
                            content=result['modes'][-1]['content']
                            def placed(frame,serial,expected):
                                actual=geometry.content(serial,frame,3)
                                if actual!=expected:return False
                                x,y,w,h=actual
                                sizes=re.findall(r'Shell viewport view=3 width=(\d+) height=(\d+)',serial)
                                return sizes and tuple(map(int,sizes[-1]))==(w,h) and pixel(frame,x+w-40,y+24,(100,160,60)) and pixel(frame,x+w-40,y+h-24,(255,0,0))
                            moved=[content[0]+20,content[1]+20,*content[2:]]
                            point(content[0]+20,content[1]-18);button(True);point(content[0]+40,content[1]+2);button(False)
                            wait('native-title-move',lambda f,s:placed(f,s,moved))
                            resized=[moved[0],moved[1],moved[2]+40,moved[3]+40]
                            point(moved[0]+moved[2]-6,moved[1]+moved[3]-6);button(True);point(moved[0]+moved[2]+34,moved[1]+moved[3]+34);button(False)
                            wait('native-corner-resize',lambda f,s:placed(f,s,resized))
                            result['gestures']={'moved_content':moved,'resized_content':resized}
                            content=resized;offset=len(text());key('ctrl',True)
                            point(content[0]+20,content[1]-18);button(True)
                            wait('held-before-suspend',lambda f,s:'buttons: 1' in s[offset:] and 'modifiers: 4' in s[offset:] and match_overlay(*f,s))
                            suspend_offset=len(text());request(1024,64)
                            wait('suspended',lambda f,s:'output-suspended physical=1024x64 logical=1024x768' in s[suspend_offset:])
                            drain_offset=len(text())
                            for position in (3000,18000,31000):call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':position}},{'type':'abs','data':{'axis':'y','value':position}}]})
                            button(False);key('ctrl',False);key('shift',True);tap('x');key('shift',False)
                            wait('reports-drained',lambda f,s:sum(map(int,re.findall(r'output-suspended-drain reports=(\d+)',s[drain_offset:])))>=5 and re.search(r'ViewKey .*LeftControl, state: Released, modifiers: 0.*Completed',s[suspend_offset:]) and re.search(r'ViewPointer .*kind: 1,.*buttons: 0.*Completed',s[suspend_offset:]))
                            result['suspension']=suspension.check(text()[suspend_offset:])
                            before=text();request(1024,768)
                            recovered=wait('same-size-resume',lambda f,s:'output-resumed width=1024 height=768' in s[len(before):] and geometry.frame(before,s[len(before):],f,1024,768),30)
                            if recovered['content']!=content:raise ValueError('ghost drag changed native bounds')
                            result['suspension']['resume']=recovered
                            click(70,20);wait('resume-popup',lambda f,s:match_overlay(*f,s,popup=True));edit(160,398,2)
                            states=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',text());prior=states[-1];start=int(prior[4]);offset=len(text());tap('a')
                            def changed(frame,serial):
                                states=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',serial)
                                return states and states[-1][:2]==prior[:2] and states[-1][3]=='1' and tuple(map(int,states[-1][4:]))==(start+1,start+1) and re.search(r"ViewKey .*Us\('a'\), state: Pressed, modifiers: 0.*Completed",serial[offset:]) and match_overlay(*frame,serial,popup=True)
                            wait('resume-unmodified-input',changed);result['suspension']['unmodified_input']=True
                            click(70,20);wait('resume-body',lambda f,s:geometry.content(s,f,3) and match_overlay(*f,s))
                            click(content[0]+content[2]-20,content[1]-18)
                            wait('secondary-closed',lambda f,s:nav.retired(s,3) and primary(f,s))
                            call('quit');assert process.wait(timeout=10)==0
                            result.update(secondary_retired=True,qemu_exit=0)
                            (out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
    finally:
        if process is not None and process.poll() is None: process.kill(); process.wait()
        if fixture is not None and fixture.poll() is None: fixture.terminate(); fixture.wait(timeout=5)


if __name__ == '__main__': main()
