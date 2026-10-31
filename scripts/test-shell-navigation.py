#!/usr/bin/env python3
"""Physical ARM/x86 browser chrome navigation/history/reload through public engine APIs."""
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
from urllib.parse import urlsplit
import shell_replay
from shell_oracle import match_body, match_overlay, proofs

root = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('mode', root/'scripts/test-gpu-mode.py')
mode = importlib.util.module_from_spec(spec); spec.loader.exec_module(mode)

nav_spec=importlib.util.spec_from_file_location('navigation_oracle',root/'tests/shell-navigation/oracle.py')
nav=importlib.util.module_from_spec(nav_spec);nav_spec.loader.exec_module(nav)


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
    shutil.copyfile(root/'tests/shell-navigation/oracle.py',out/'executed-navigation-oracle.py')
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
                                checked_serial=text()
                                if predicate(frame, checked_serial):
                                    checked[name]={'capture':f'{name}-{attempt-1}.ppm','serial_end':len(checked_serial)}
                                    (out/'progress.json').write_text(json.dumps(checked,indent=2)+'\n')
                                    return frame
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
                        checked={}
                        editors={}
                        def edit(x,y,view):
                            key=(x,y,view,current(view)[0] if view!=2 else 2)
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
                        saved_markers={}
                        def current(view):
                            record=nav.current(text(),view)
                            if record is None:raise ValueError(f'no public current document for{view}')
                            return record
                        def url_entry(url,view):
                            nonlocal pace_ui
                            previous=current(view)[2]
                            chord('ctrl','l')
                            def selected(frame,serial):
                                values=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',serial)
                                return (values and values[-1][0]=='2' and values[-1][3]=='1'
                                    and tuple(map(int,values[-1][4:]))==(0,len(previous)) and match_overlay(*frame,serial))
                            wait(f'address-{view}-{len(checked)}',selected)
                            pace_ui=True
                            try:
                                for char in url:
                                    if char==':':chord('shift','semicolon')
                                    else:tap({'/':'slash','.':'dot','-':'minus'}.get(char,char))
                            finally:pace_ui=False
                            # Enter may activate another view; its release follows native focus.
                            tap('ret')
                        def document_ready(frame,serial,view,url,old_id=None):
                            identity=nav.ready(serial,view,url,departed=old_id)
                            if identity is None:return False
                            status=nav.marker((out/'fixture.log').read_text(errors='replace'),(https/'https-nonce').read_text(),saved_markers,view,identity,url)
                            right=950 if view==1 else 806
                            good=status and loaded(frame,serial,view) and pixel(frame,right,132,status)
                            if good:saved_markers[(view,identity)]=(url,status)
                            return bool(good)
                        def request_count(path):
                            log=(out/'fixture.log').read_text(errors='replace')
                            return log.count(f'NAVIGATION RESPONSE page={path[-1]} ') if path.startswith('/shell-navigation/') else log.count(f'GET {path} host=aluminos.test ')
                        def navigate(view,url,label):
                            old=current(view)[0];path=urlsplit(url).path;requests=request_count(path)
                            url_entry(url,view)
                            wait(label,lambda f,s:document_ready(f,s,view,url,old) and request_count(path)>requests,35)
                        def history(view,delta,url,label):
                            old=current(view)[0];click((88 if delta<0 else 116)+(16 if view==3 else 0),90)
                            wait(label,lambda f,s:document_ready(f,s,view,url,old),35)
                        def reload(view,url,label):
                            old=current(view)[0];path=urlsplit(url).path;requests=request_count(path)
                            click(926 if view==1 else 782,90)
                            wait(label,lambda f,s:document_ready(f,s,view,url,old) and request_count(path)>requests,35)
                        def real_edit(view,label):
                            edit(160,380,view)
                            before=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',text())[-1]
                            offset=len(text());tap('n')
                            def changed(frame,serial):
                                values=re.findall(r'editor-snapshot view=(\d+) editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+)',serial)
                                return (values and values[-1][:2]==before[:2] and values[-1][3]=='1'
                                    and int(values[-1][4])==int(values[-1][5])==int(before[4])+1
                                    and pixel(frame,950 if view==1 else 806,156,(17,196,139) if int(before[4])==0 else (157,49,221))
                                    and loaded(frame,serial,view))
                            wait(label,changed)
                        start='https://aluminos.test/shell-input';other='https://aluminos.test/shell-navigation/a';second='https://aluminos.test/shell-navigation/b'
                        wait('initial-public-document',lambda f,s:document_ready(f,s,1,start))
                        navigate(1,other,'primary-navigate')
                        reload(1,other,'primary-reload');real_edit(1,'primary-post-reload-edit')
                        history(1,-1,start,'primary-back')
                        history(1,1,other,'primary-forward')
                        # A fresh ordinary browser, never an app/profile installer.
                        click(70,20);wait('launcher',lambda f,s:match_overlay(*f,s,popup=True))
                        edit(160,398,2);type_url()
                        wait('secondary-start',lambda f,s:'Shell browser startup id=2 view=3 status=0' in s and document_ready(f,s,3,start),40)
                        navigate(3,second,'secondary-navigate')
                        history(3,-1,start,'secondary-back')
                        history(3,1,second,'secondary-forward')
                        reload(3,second,'secondary-reload');real_edit(3,'secondary-post-reload-edit')
                        click(828,90)
                        wait('secondary-closed',lambda f,s:nav.retired(s,3) and document_ready(f,s,1,other))
                        real_edit(1,'primary-resumed-edit')
                        # Rejected protocol must preserve actual document and UI.
                        old=current(1);offset=len(text());url_entry('http://aluminos.test/shell-navigation/a',1)
                        def rejected(frame,serial):
                            values=proofs(serial[offset:],'overlay')
                            return (values and any(x==18 and h==53 for x,y,w,h in values[-1][4])
                                and nav.current(serial,1)==old and match_overlay(*frame,serial[offset:]))
                        wait('reject-plain-http',rejected)
                        call('quit');assert process.wait(timeout=10)==0
                        (out/'result.json').write_text(json.dumps({'navigation':True,'history':True,'reload':True,
                            'primary_and_secondary_input':True,'secondary_retired':True,'http_rejected':True,
                            'primary_close':False,'saved_documents':{f'{view}:{identity}':{'url':value[0],'marker':value[1]} for (view,identity),value in saved_markers.items()},'stages':checked,'qemu_exit':process.returncode},indent=2)+'\n')
    finally:
        if process is not None and process.poll() is None: process.kill(); process.wait()
        if fixture is not None and fixture.poll() is None: fixture.terminate(); fixture.wait(timeout=5)


if __name__ == '__main__': main()
