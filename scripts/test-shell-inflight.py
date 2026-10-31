#!/usr/bin/env python3
"""Actual ARM/x86 adopted-key/output-mode overlap with retained rendering."""
import sys
sys.dont_write_bytecode = True
import argparse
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
import struct
import time
import shell_replay
from shell_oracle import match_body, match_overlay, proofs

root = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('mode', root/'scripts/test-gpu-mode.py')
mode = importlib.util.module_from_spec(spec); spec.loader.exec_module(mode)

inflight_spec=importlib.util.spec_from_file_location('inflight_oracle',root/'tests/shell-inflight/oracle.py')
inflight=importlib.util.module_from_spec(inflight_spec);inflight_spec.loader.exec_module(inflight)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('boot',type=Path);parser.add_argument('output',type=Path)
    parser.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64')
    options=parser.parse_args();boot=options.boot.resolve();out=options.output.resolve()
    if not any(out.is_relative_to(root/p) for p in ('target', 'artifacts')):
        raise ValueError('ignored output required')
    out.mkdir(parents=True, exist_ok=False)
    shutil.copyfile(__file__,out/'executed-helper.py')
    shutil.copyfile(root/'scripts/shell_replay.py',out/'executed-replay-contract.py')
    shutil.copyfile(root/'tests/shell-inflight/oracle.py',out/'executed-inflight-oracle.py')
    shutil.copytree(root/'tests/shell-inflight/fixtures',out/'glyph-fixtures')
    clock = (boot/'clock-prelaunch.txt').read_text()
    anchors = re.findall(r'^window-start=(\d+)$', clock, re.M)
    if len(anchors) != 1 or not 0 <= time.time()-int(anchors[0]) <= 285:
        raise ValueError('fresh authenticated launch clock required')
    https = out/'https'; shutil.copytree(boot/'https', https)
    (https/'ready').unlink(missing_ok=True)
    environment = dict(os.environ, PYTHONDONTWRITEBYTECODE='1')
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
            args = shlex.split((boot/'command.txt').read_text())
            if args[0] == 'cd': args = args[3:]
            while '-qmp' in args:
                index = args.index('-qmp'); del args[index:index+2]
            args = [a for a in args if a != '-S']
            shell_replay.validate(args,options.target)
            for i, arg in enumerate(args):
                if 'if=pflash' in arg and 'readonly=on' not in arg:
                    old = arg.split('file=', 1)[1]
                    shell_replay.firmware(boot,out/'VARS.fd',options.target)
                    args[i] = arg.replace(old, str(out/'VARS.fd'))
            with tempfile.TemporaryDirectory(prefix='aluminos-shell-input-') as sockets:
                qmp = Path(sockets)/'qmp';vnc=Path(sockets)/'vnc'
                args += ['-S','-qmp',f'unix:{qmp},server=on,wait=off','-vnc',f'unix:{vnc}']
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
                            path = out/name; call('screendump', {'filename':str(path)})
                            header = path.read_bytes().split(b'\n',3)
                            assert header[0] == b'P6' and header[2] == b'255'
                            width,height = map(int,header[1].split()); assert len(header[3]) == width*height*3
                            return width,height,header[3]
                        def wait(name, predicate, seconds=20):
                            deadline = time.monotonic()+seconds; attempt = 0
                            while True:
                                frame = capture(f'{name}-{attempt}.ppm'); attempt += 1
                                if 'TEST FAIL' in text() or 'VERIFICATION FAILED' in text(): raise RuntimeError(text()[-3000:])
                                if predicate(frame, text()): return frame
                                if time.monotonic()>deadline: raise TimeoutError(name)
                                time.sleep(.15)
                        def pixel(frame, x, y, rgb):
                            width,height,data = frame
                            return 0 <= x < width and 0 <= y < height and tuple(data[(y*width+x)*3:(y*width+x)*3+3]) == rgb
                        def click(x,y):
                            call('input-send-event', {'events':[{'type':'abs','data':{'axis':'x','value':round(x*32767/1023)}},{'type':'abs','data':{'axis':'y','value':round(y*32767/767)}}]})
                            for down in (True,False): call('input-send-event', {'events':[{'type':'btn','data':{'button':'left','down':down}}]})
                        pace_ui=False
                        def key(code,down):
                            offset=len(text())
                            call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':code}}}]})
                            if pace_ui and options.target=='x86_64':
                                deadline=time.monotonic()+20
                                while shell_replay.key_completed(text()[offset:],2,code,down) is None:
                                    if time.monotonic()>deadline:raise TimeoutError(f'physical UI key completion {code} {down}')
                                    time.sleep(.01)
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
                                    if key not in editors and (old is None or old[0]!=last[0] or old[1]!=last[1] or old[3]=='0'):
                                        editors[key]=int(last[1]);return
                                if time.monotonic()>deadline:raise TimeoutError(f'actual editor focus {key}')
                                time.sleep(.02)
                        def type_url():
                            nonlocal pace_ui
                            pace_ui=True
                            try:
                                chord('ctrl','a')
                                for char in 'https://aluminos.test/shell-input':
                                    if char == ':': chord('shift','semicolon')
                                    else: tap({'/':'slash','.':'dot','-':'minus'}.get(char,char))
                            finally:pace_ui=False
                            # Enter may activate another view; its release follows native focus.
                            tap('ret')
                        def loaded(frame, serial, view):
                            return match_body(*frame,serial,view=view) and match_overlay(*frame,serial)
                        call('qmp_capabilities'); call('cont')
                        wait('panel',lambda f,s:'shell-start status=0' in s and match_overlay(*f,s),60)
                        wait('initial-browser',lambda f,s:loaded(f,s,1) and re.search(r'Shell browser document view=1 id=\d+ complete=true url=https://aluminos\.test/shell-input(?=\r?\n|$)',s) and pixel(f,950,132,(180,0,0)),45)
                        # Existing finite fixture only; normal app/ordinary
                        # browser/default profiles never select this workload.
                        click(70,20);wait('launcher',lambda f,s:match_overlay(*f,s,popup=True))
                        edit(160,398,2);type_url()
                        wait('browser3',lambda f,s:'Shell browser startup id=2 view=3 status=0' in s and loaded(f,s,3) and pixel(f,806,132,(180,0,0)),40)
                        edit(160,380,3)
                        def overlay(frame,serial,width,height):
                            records=[p for p in proofs(serial,'overlay') if p[0]==2]
                            return records and (0,0,width,40) in records[-1][4] and match_overlay(*frame,serial)
                        with mode.connect(vnc,process) as screen:
                            assert mode.exact(screen,12)==b'RFB 003.008\n';screen.sendall(b'RFB 003.008\n')
                            choices=mode.exact(screen,mode.exact(screen,1)[0]);assert 1 in choices
                            screen.sendall(b'\x01');assert mode.exact(screen,4)==b'\0'*4;screen.sendall(b'\x01')
                            header=mode.exact(screen,24);mode.exact(screen,struct.unpack('>I',header[20:])[0]);screen.sendall(struct.pack('>BBHi',2,0,1,-308))
                            def mode_request(width,height):screen.sendall(struct.pack('>BBHHBBIHHHHI',251,0,width,height,1,0,0,0,0,width,height,0))
                            def adopt(view,label,offset):
                                until=time.monotonic()+5
                                while True:
                                    values=re.findall(rf'Shell input adopted view={view} token=(\d+) key=\d+ label={label} down=1',text()[offset:])
                                    if values:return int(values[-1])
                                    if time.monotonic()>until:raise TimeoutError('real adopted key before mode')
                                    time.sleep(.001)
                            before=len(text());key('b',True);token=adopt(3,98,before);mode_request(640,480)
                            def body_done(frame,serial):
                                after=serial[before:]
                                states=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',after)
                                return (frame[:2]==(640,480) and 'Shell viewport view=3 width=640 height=404' in after
                                    and 'Shell viewport view=2 width=640 height=480' in after
                                    and inflight.browser_order(after,token)
                                    and sum(int(value)==token for value in re.findall(r'Shell input completed view=3 token=(\d+) status=0',after))==1
                                    and states and states[-1][0]=='3' and states[-1][4:]==('1','1')
                                    and pixel(frame,600,148,(32,160,144)) and loaded(frame,serial,3) and overlay(frame,after,640,480))
                            wait('browser-key-mode',body_done,30);key('b',False)
                            result={'browser':{'view':3,'token':token,'mode_before_ack':True,'viewport_after_ack':[640,404],'exactly_one_b_painted':True},'ui_attempts':[]}
                            # Keep the same actual client/realm; no synthetic key
                            # adoption or added dispatcher/timer/checkpoint.
                            for attempt in range(4):
                                chord('ctrl','l')
                                def selected(frame,serial):
                                    states=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',serial)
                                    return states and states[-1][0]=='2' and states[-1][3]=='1' and states[-1][4]=='0' and int(states[-1][5])>0 and match_overlay(*frame,serial)
                                wait(f'ui-address-{attempt}',selected)
                                width,height=(800,600) if attempt%2==0 else (1024,768)
                                start=len(text());key('a',True);adopt(2,97,start);mode_request(width,height)
                                def ui_done(frame,serial):
                                    after=serial[start:]
                                    return frame[:2]==(width,height) and f'Shell viewport view=2 width={width} height={height}' in after and overlay(frame,after,width,height) and inflight.address_a(frame)
                                wait(f'ui-mode-{attempt}',ui_done,20);key('a',False)
                                proof=inflight.retry(text()[start:],2,width,height);result['ui_attempts'].append(proof)
                                if proof:break
                            if not result['ui_attempts'][-1]:raise ValueError('no actual UI2 key/resize Busy overlap in four bounded attempts')
                            call('quit');assert process.wait(timeout=10)==0
                            result.update(qemu_exit=process.returncode,ordinary_default_coverage=False)
                            (out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
    finally:
        if process is not None and process.poll() is None: process.kill(); process.wait()
        if fixture is not None and fixture.poll() is None: fixture.terminate(); fixture.wait(timeout=5)


if __name__ == '__main__': main()
