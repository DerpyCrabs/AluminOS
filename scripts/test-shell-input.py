#!/usr/bin/env python3
"""Physical ARM/x86 guest editing through the ONE native Interaction service."""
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
import time
import shell_replay
from shell_oracle import match_body, match_overlay

root = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('mode', root/'scripts/test-gpu-mode.py')
mode = importlib.util.module_from_spec(spec); spec.loader.exec_module(mode)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('boot',type=Path);parser.add_argument('output',type=Path)
    parser.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64')
    parser.add_argument('--ctrl-l',action='store_true',help='require post-close address selection and connected focus controls')
    options=parser.parse_args();boot=options.boot.resolve();out=options.output.resolve()
    if not any(out.is_relative_to(root/p) for p in ('target', 'artifacts')):
        raise ValueError('ignored output required')
    out.mkdir(parents=True, exist_ok=False)
    shutil.copyfile(__file__,out/'executed-helper.py')
    shutil.copyfile(root/'scripts/shell_replay.py',out/'executed-replay-contract.py')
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
                qmp = Path(sockets)/'qmp'
                args += ['-S', '-qmp', f'unix:{qmp},server=on,wait=off']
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
                        def revision_checks(view, right):
                            edit(160,380,view); tap('r')
                            wait(f'focus-roundtrip-{view}',lambda f,s:loaded(f,s,view) and pixel(f,right,132,(100,160,60)))
                            tap('s')
                            wait(f'selection-roundtrip-{view}',lambda f,s:loaded(f,s,view) and pixel(f,right,132,(32,160,144)))
                        def both(frame,serial,view):
                            # The fixture paints this status only from actual input values.
                            width,_,data=frame
                            return loaded(frame,serial,view) and tuple(data[(490*width+100)*3:(490*width+100)*3+3]) == (199,238,212)
                        call('qmp_capabilities'); call('cont')
                        wait('panel',lambda f,s:'shell-start status=0' in s and match_overlay(*f,s),60)
                        wait('initial-browser',lambda f,s:loaded(f,s,1) and re.search(r'Shell browser document view=1 id=\d+ complete=true url=https://aluminos\.test/shell-input(?=\r?\n|$)',s) and pixel(f,950,132,(180,0,0)),45)
                        # Navigate the actual unchanged primary browser through its UI chrome.
                        revision_checks(1,950)
                        for code in 'caf': tap(code)
                        chord('alt','apostrophe'); tap('e')
                        chord('ctrl','a'); chord('ctrl','c')
                        edit(600,380,1); chord('ctrl','v')
                        wait('primary-clipboard',lambda f,s:both(f,s,1))
                        # Same clipboard survives root UI editing and creation of a fresh browser view.
                        click(70,20)
                        wait('launcher',lambda f,s:match_overlay(*f,s,popup=True))
                        edit(160,398,2); type_url()
                        wait('extra-document',lambda f,s:'Shell browser startup id=2 view=3 status=0' in s and loaded(f,s,3) and pixel(f,806,132,(180,0,0)))
                        revision_checks(3,806)
                        chord('ctrl','v'); edit(600,380,3); chord('ctrl','v')
                        wait('shared-clipboard',lambda f,s:both(f,s,3))
                        edit(160,380,3); chord('ctrl','a'); tap('backspace')
                        chord('ctrl','spc')
                        for code in 'nihao': tap(code)
                        def preedit(frame,serial):
                            width,_,data=frame
                            underline=sum(tuple(data[(y*width+x)*3:(y*width+x)*3+3])==(40,80,180) for y in range(338,460) for x in range(80,435))
                            return 'preedit=nihao presented' in serial and underline>=12 and match_overlay(*frame,serial)
                        wait('native-preedit',preedit)
                        tap('spc')
                        wait('ime-commit',lambda f,s:loaded(f,s,3) and pixel(f,806,156,(17,196,139)))
                        chord('ctrl','a'); chord('ctrl','c')
                        click(828,90)
                        wait('closed-extra',lambda f,s:'shell-closed view=3 proof=1' in s and loaded(f,s,1) and pixel(f,950,132,(32,160,144)))
                        edit(600,380,1); chord('ctrl','a'); chord('ctrl','v')
                        wait('primary-resumed',lambda f,s:loaded(f,s,1) and pixel(f,950,156,(157,49,221)))
                        (out/'normal-result.txt').write_text(f'PASS actual {options.target} editing, revision vetoes, shared clipboard, semantic IME commit, real close/join/FIFO and resumed primary; CJK glyph fallback unverified\n')
                        if options.ctrl_l:
                            chord('ctrl','spc') # Restore Latin after real IME commit.
                            chord('ctrl','l')
                            def selected_address(frame,serial):
                                snapshots=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',serial)
                                return (snapshots and snapshots[-1][0]=='2' and snapshots[-1][3]=='1'
                                    and tuple(map(int,snapshots[-1][4:]))==(0,33)
                                    and 'Shell connected-focus editor=preserved selection=0..33' in serial
                                    and 'Shell connected-focus button=preserved' in serial
                                    and match_overlay(*frame,serial))
                            wait('ctrl-l-browser',selected_address)
                        counts=re.findall(r'Shell interaction-notifications primary-focus=(\d+) primary-control=(\d+) ui-focus=(\d+) ui-control=(\d+) retired-focus=(\d+) retired-control=(\d+)',text())
                        assert counts and all(int(n)>0 for n in counts[-1][:5]), 'real primary forward, UI routes and retired ignore must all execute'
                        call('quit'); assert process.wait(timeout=10)==0
                        (out/'result.txt').write_text(f'PASS actual {options.target}/'+('TCG' if options.target=='x86_64' else 'KVM')+' normal input'+ (' plus post-close CtrlL and connected focus controls' if options.ctrl_l else '')+'; CJK glyph fallback unverified\n')
    finally:
        if process is not None and process.poll() is None: process.kill(); process.wait()
        if fixture is not None and fixture.poll() is None: fixture.terminate(); fixture.wait(timeout=5)


if __name__ == '__main__': main()
