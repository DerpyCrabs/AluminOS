"""Owned mind/KVM real Library geometry; ordinary copied backend/frontend only."""
import argparse
import contextlib
import http.client
import importlib.util
import json
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import tempfile
import time
from urllib.parse import parse_qs,urlsplit

ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
kvm=load('app_kvm',Path(__file__).with_name('kvm_modes.py'))
mode=load('app_vnc',ROOT/'scripts/test-gpu-mode.py')
geometry=load('app_geometry',ROOT/'tests/desktop-media/mode_oracle.py')
layout=load('app_rows',ROOT/'scripts/test-shell-layout.py')
native=load('app_native',ROOT/'tests/desktop-media/native_oracle.py')
browser=load('app_browser',ROOT/'tests/shell-replay/mode_oracle.py')
shell=load('app_shell',ROOT/'scripts/shell_replay.py')


def root_listing(requests):
    for path in re.findall(r'DERP GET (\S+) status=200(?=\s|$)',requests):
        url=urlsplit(path);query=parse_qs(url.query,keep_blank_values=True)
        if url.path=='/api/files' and query.get('dir')==[''] and query.get('virtual_browser')==['true'] and query.get('offset')==['0']:
            return True
    return False


def fixture_inputs(path):
    path=Path(path).resolve();row=json.loads((path/'inputs.json').read_text())
    if row['origin']!='http://127.0.0.1:32500' or Path(row['cwd']).resolve()!=path:
        raise ValueError('explicit dedicated mind backend fixture required')
    if (path/'backend').is_symlink() or kvm.sha(path/'backend')!=row['backend']['sha256']:raise ValueError('backend changed')
    if any(p.is_symlink() for p in (path/'dist/client').rglob('*')):raise ValueError('frontend symlink')
    if row['command']!=[str(path/'backend'),'--production','--config-path',str(path/'config.json')]:
        raise ValueError('owned backend command required')
    config=json.loads((path/'config.json').read_text())
    if config!={'port':32500,'mediaDirs':[{'path':str(path/'library'),'name':'Media','editableFolders':['Source','CopyTarget','MoveTarget','arm-notes.txt']}],'dataPath':str(path/'state')}:
        raise ValueError('owned fixture configuration required')
    files={p.relative_to(path/'dist/client').as_posix() for p in (path/'dist/client').rglob('*') if p.is_file()}
    if files!=set(row['frontend'])|{'assets/desktop-ux.html'}:raise ValueError('unexpected frontend file set')
    if kvm.sha(path/'dist/client/assets/desktop-ux.html')!=row['standalone_browser']:raise ValueError('standalone fixture changed')
    for name,digest in row['frontend'].items():
        if Path(name).is_absolute() or '..' in Path(name).parts or (path/'dist/client'/name).is_symlink() or kvm.sha(path/'dist/client'/name)!=digest:
            raise ValueError('normal frontend changed')
    for name,digest in row['library'].items():
        if Path(name).is_absolute() or '..' in Path(name).parts or (path/'library'/name).is_symlink() or kvm.sha(path/'library'/name)!=digest:
            raise ValueError('fixture data changed')
    return row


def run(image,fixture,bundle,out):
    kvm.x86.require_mind_lane()
    image,fixture,bundle,out=map(lambda p:Path(p).resolve(),(image,fixture,bundle,out))
    if not any(out.is_relative_to(ROOT/name) for name in ('target','artifacts')):raise ValueError('ignored owned output required')
    prepared=fixture_inputs(fixture)
    for port in (32500,8443):
        with socket.socket() as admission:admission.bind(('127.0.0.1',port))
    out.mkdir(parents=True,exist_ok=False)
    args,env=kvm.prepare(image,out,bundle)
    env['ALUMINOS_DERP_ORIGIN']=prepared['origin']
    result={'passed':False,'scope':'stable baseline real app geometry; no latest theme/server-choice/media acceptance','fixture_inputs_sha256':kvm.sha(fixture/'inputs.json'),'modes':[]}
    kvm.x86.record(out/'fixture-inputs.json',prepared)
    executed=out/'executed-app';executed.mkdir()
    dependencies=('tests/x86-platform/app_modes.py','scripts/test-gpu-mode.py','scripts/test-shell-layout.py',
                  'tests/desktop-media/mode_oracle.py','tests/desktop-media/native_oracle.py',
                  'tests/shell-replay/mode_oracle.py','scripts/shell_replay.py','scripts/shell_oracle.py')
    for relative in dependencies:
        destination=executed/relative;destination.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(ROOT/relative,destination)
    kvm.x86.record(executed/'manifest.json',{relative:kvm.sha(executed/relative) for relative in dependencies})
    children=[];process=None
    with contextlib.ExitStack() as cleanup:
        def stop_children():
            for name,child in reversed(children):
                if child.poll() is None:
                    child.terminate()
                    try:child.wait(timeout=5)
                    except subprocess.TimeoutExpired:child.kill();child.wait()
            result['owned_processes_gone']=all(not Path(f'/proc/{child.pid}').exists() for _,child in children)
            if not result['owned_processes_gone']:result['passed']=False
            kvm.x86.record(out/'result.json',result)
        cleanup.callback(stop_children)
        def spawn(name,argv,cwd,environment):
            log=cleanup.enter_context((out/(name+'.log')).open('wb'))
            child=subprocess.Popen(argv,cwd=cwd,env=environment,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
            children.append((name,child));kvm.x86.record(out/(name+'-process.json'),{'pid':child.pid,'argv':argv,'cwd':str(cwd),'start_ticks':Path(f'/proc/{child.pid}/stat').read_text().split()[21]})
            return child
        try:
            backend=spawn('backend',prepared['command'],fixture,env)
            deadline=time.monotonic()+15
            while True:
                try:
                    connection=http.client.HTTPConnection('127.0.0.1',32500,timeout=1)
                    connection.request('GET','/api/files?virtual_browser=true&dir=&offset=0');response=connection.getresponse();body=response.read();connection.close()
                    if response.status==200:
                        listing=json.loads(body)
                        if not any(row.get('path')=='arm-colors.png' for row in listing.get('files',[])):raise ValueError('real populated fixture listing missing')
                        (out/'backend-root-response.json').write_bytes(body);break
                except (OSError,http.client.HTTPException):pass
                if backend.poll() is not None or time.monotonic()>deadline:raise TimeoutError('owned backend startup')
                time.sleep(.05)
            gateway=out/'fixture-host.py';shutil.copyfile(ROOT/'xtask/https_fixture.py',gateway)
            kvm.x86.record(out/'gateway-input.json',{'sha256':kvm.sha(gateway),'origin':prepared['origin']})
            spawn('fixture',[str(Path('/usr/bin/python3')),'-B',str(gateway),'serve_browser',str(out/'https')],out,env)
            deadline=time.monotonic()+10
            while not (out/'https/ready').exists():
                if any(child.poll() is not None for _,child in children) or time.monotonic()>deadline:raise TimeoutError('owned HTTPS gateway startup')
                time.sleep(.02)
            with tempfile.TemporaryDirectory(prefix='aluminos-app-modes-') as sockets:
                qmp,vnc=Path(sockets)/'qmp',Path(sockets)/'vnc'
                args += ['-S','-qmp',f'unix:{qmp},server=on,wait=off','-vnc',f'unix:{vnc}']
                kvm.x86.record(out/'argv.json',args)
                serial=cleanup.enter_context((out/'serial.log').open('wb'));error=cleanup.enter_context((out/'stderr.log').open('wb'))
                process=subprocess.Popen(args,cwd=out,env=env,stdout=serial,stderr=error,start_new_session=True);children.append(('qemu',process))
                shutil.copyfile(__file__,out/'executed-app-modes.py')
                kvm.x86.record(out/'qemu-process.json',{'pid':process.pid,'start_ticks':Path(f'/proc/{process.pid}/stat').read_text().split()[21]})
                with mode.connect(qmp,process) as peer:
                    reader=peer.makefile('rb');transcript=cleanup.enter_context((out/'qmp.jsonl').open('w'));sequence=0
                    def receive():
                        line=reader.readline()
                        if not line:raise RuntimeError('owned QMP disconnected')
                        value=json.loads(line);transcript.write(json.dumps(value)+'\n');transcript.flush();return value
                    if 'QMP' not in receive():raise ValueError('QMP greeting missing')
                    def call(name,arguments=None):
                        nonlocal sequence
                        sequence+=1;request={'execute':name,'arguments':arguments or {},'id':sequence}
                        transcript.write(json.dumps({'send':request})+'\n');transcript.flush();peer.sendall(json.dumps(request).encode()+b'\n')
                        while True:
                            reply=receive()
                            if reply.get('id')==sequence:
                                if 'error' in reply:raise RuntimeError(reply)
                                return reply['return']
                    def text():return (out/'serial.log').read_text(errors='replace')
                    def requests():return (out/'fixture.log').read_text(errors='replace')
                    def capture(name):
                        path=out/name;call('screendump',{'filename':str(path)})
                        frame=kvm.scanout(path.read_bytes())
                        return frame,f'P6\n{frame[0]} {frame[1]}\n255\n'.encode()+frame[2]
                    stages={};current=[1024,768]
                    def wait(name,predicate,seconds=30):
                        deadline=time.monotonic()+seconds;attempt=0
                        while True:
                            frame,data=capture(f'{name}-{attempt}.ppm');attempt+=1;s=text()
                            if any(child.poll() is not None for name,child in children if name!='qemu'):raise RuntimeError('owned backend/gateway exited')
                            if process.poll() is not None or re.search(r'TEST FAIL|VERIFICATION FAILED|panicked at|owner-failure',s):raise RuntimeError('guest failed')
                            try:value=predicate(frame,data,s)
                            except ValueError as error:
                                with (out/'rejections.jsonl').open('a') as log:log.write(json.dumps({'stage':name,'error':str(error),'capture':attempt-1})+'\n')
                                value=False
                            if value:
                                stages[name]={'capture':f'{name}-{attempt-1}.ppm','serial_end':len(s)};kvm.x86.record(out/'stages.json',stages)
                                return {**value,**stages[name]} if isinstance(value,dict) else frame
                            if time.monotonic()>deadline:raise TimeoutError(name)
                            time.sleep(.2)
                    def point(x,y):call('input-send-event',{'events':[{'type':'abs','data':{'axis':axis,'value':round(value*32767/(extent-1))}} for axis,value,extent in (('x',x,current[0]),('y',y,current[1]))]})
                    def button(down):call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
                    def click(x,y):point(x,y);button(True);button(False)
                    def painted(frame,s,view):return geometry.shell.match_body(*frame,s,view=view) and geometry.shell.match_overlay(*frame,s)
                    def primary(frame,data,s):return painted(frame,s,1) and shell.primary_layout(frame,browser.content(s,frame,1))
                    def app(frame,data,s,view):
                        bounds=browser.content(s,frame,view)
                        return painted(frame,s,view) and layout.library_rows(frame,*bounds)
                    call('qmp_capabilities');enabled=call('query-kvm')
                    if enabled!={'enabled':True,'present':True}:raise ValueError('actual mind KVM required')
                    kvm.x86.record(out/'qmp-preflight.json',{'kvm':enabled,'pci':call('query-pci'),'cpus':call('query-cpus-fast')})
                    call('cont')
                    wait('primary',primary,60)
                    if 'GET /shell-input host=aluminos.test' not in requests():raise ValueError('primary fixture was not handled locally')
                    click(70,20);wait('launcher',lambda f,d,s:geometry.shell.match_overlay(*f,s,popup=True))
                    serial_offset=len(text());http_offset=len(requests());click(180,310)
                    def ready(frame,data,s):
                        launched=re.findall(r'derp-native launch view=(\d+) status=0 producer=1',s[serial_offset:])
                        if len(launched)!=1:return False
                        view=int(launched[0])
                        if not native.launch_prerequisites(s,requests(),view) or not root_listing(requests()[http_offset:]) or not app(frame,data,s,view):return False
                        return {'view':view,'content':browser.content(s,frame,view)}
                    result['initial_app']=wait('app-ready',ready,60);view=result['initial_app']['view']
                    with mode.connect(vnc,process) as screen:
                        if mode.exact(screen,12)!=b'RFB 003.008\n':raise ValueError('VNC protocol')
                        screen.sendall(b'RFB 003.008\n');security=mode.exact(screen,mode.exact(screen,1)[0])
                        if 1 not in security:raise ValueError('owned VNC security')
                        screen.sendall(b'\x01')
                        if mode.exact(screen,4)!=bytes(4):raise ValueError('VNC admission')
                        screen.sendall(b'\x01');header=mode.exact(screen,24);mode.exact(screen,struct.unpack('>I',header[20:])[0]);screen.sendall(struct.pack('>BBHi',2,0,1,-308))
                        for width,height in ((800,600),(1025,769),(1280,720),(640,480),(1024,768)):
                            before=text();screen.sendall(struct.pack('>BBHHBBIHHHHI',251,0,width,height,1,0,0,0,0,width,height,0));current[:]=[width,height]
                            checked=wait(f'mode-{width}x{height}',lambda f,d,s:geometry.frame(before,s[len(before):],d,width,height,view) if app(f,d,s,view) else False)
                            result['modes'].append(checked)
                            focused_at=len(text());click(200,20)
                            wait(f'primary-{width}x{height}',lambda f,d,s:re.search(r'ViewFocus .*NodeId\(3\).*active: true.*Completed',s[focused_at:]) and primary(f,d,s))
                            focused_at=len(text());click(420,20)
                            wait(f'app-{width}x{height}',lambda f,d,s:re.search(r'ViewFocus .*NodeId\(15\).*active: true.*Completed',s[focused_at:]) and app(f,d,s,view))
                            kvm.x86.record(out/'progress.json',result)
                        bounds=result['modes'][-1]['content'];closed_at=len(text());click(bounds[0]+bounds[2]-20,bounds[1]-18)
                        wait('app-closed',lambda f,d,s:geometry.shell.retired(s,view) and f'Shell application close view={view} request-status=0' in s[closed_at:] and primary(f,d,s))
                    call('quit')
                    if process.wait(timeout=10)!=0:raise ValueError('owned QEMU quit failed')
                    result.update(passed=True,app_retired=True,quit_acknowledged=True,qemu_exit=0)
        except BaseException as error:
            result.update(passed=False,error=str(error));raise


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('image','fixture','bundle','output'):parser.add_argument(name,type=Path)
    options=parser.parse_args();run(options.image,options.fixture,options.bundle,options.output)
