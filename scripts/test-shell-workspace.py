#!/usr/bin/env python3
"""Actual KVM shell maximize/restore, simultaneous tiled views and reference themes."""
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
import shell_timeout
import shell_stress
from shell_oracle import match_body, match_overlay

root = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('mode', root/'scripts/test-gpu-mode.py')
mode = importlib.util.module_from_spec(spec); spec.loader.exec_module(mode)

def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
geometry=load('browser_modes',root/'tests/shell-replay/mode_oracle.py')
suspension=load('browser_suspension',root/'tests/shell-layout/suspension_oracle.py')
nav=load('browser_mode_retirement',root/'tests/shell-navigation/oracle.py')
workspace=load('workspace_oracle',root/'tests/shell-workspace/oracle.py')
server=load('workspace_server_oracle',root/'tests/shell-workspace/server_oracle.py')
native_app=load('workspace_native_app_oracle',root/'tests/desktop-media/native_oracle.py')


def initial_mode(args):
    """Pin this fixed-coordinate fixture, preserving every other GPU argument."""
    devices=[i+1 for i,arg in enumerate(args[:-1]) if arg=='-device' and args[i+1].split(',')[0]=='virtio-gpu-pci']
    if len(devices)!=1:raise ValueError('one native GPU required')
    index=devices[0];original=args[index];parts=original.split(',')
    for key,value in (('xres','1024'),('yres','768')):
        present=[part for part in parts[1:] if part.startswith(key+'=')]
        if present and present!=[key+'='+value]:raise ValueError('workspace fixture requires explicit 1024x768 initial mode')
        if not present:parts.append(key+'='+value)
    result=args.copy();result[index]=','.join(parts)
    return result,original


def prepare_launch(boot,out,target,bundle):
    if bundle:
        if target!='x86_64':raise ValueError('mind bundle requires explicit x86 target')
        kvm_inputs=load('workspace_mind_kvm',root/'tests/x86-platform/kvm_modes.py')
        return kvm_inputs.prepare_workspace(boot,out,bundle)
    else:
        if target!='aarch64':raise ValueError('x86 workspace replay requires an authenticated mind bundle')
        clock = (boot/'clock-prelaunch.txt').read_text()
        anchors = re.findall(r'^window-start=(\d+)$', clock, re.M)
        if len(anchors) != 1 or not 0 <= time.time()-int(anchors[0]) <= 285:
            raise ValueError('fresh authenticated launch clock required')
        shutil.copytree(boot/'https', out/'https')
    return None,None


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('boot',type=Path);parser.add_argument('output',type=Path)
    parser.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64')
    parser.add_argument('--mind-kvm-bundle',type=Path,help='explicit mind runtime; boot is a packaged build-only x86 image')
    parser.add_argument('--x86-stack-preflight',action='store_true',help='explicit bounded HMP stack read and physical input resume check on mind')
    parser.add_argument('--alt-tab-controls',action='store_true',help='bounded native two-browser physical switching gate; reviewed ARM contract required')
    parser.add_argument('--alt-tab-contract',type=Path)
    parser.add_argument('--alt-tab-contract-sha256')
    parser.add_argument('--cycles',type=int,default=0,help='additional bounded tile/input/restore/input cycles')
    parser.add_argument('--fatal-build13-gdb',action='store_true',help='read-only ARM build13 timeout registers and known vtable/canary addresses')
    parser.add_argument('--gdb-preflight',action='store_true',help='with build13 diagnostics, capture live regs after readiness and require resumed physical input')
    parser.add_argument('--server-controls',action='store_true',help='exercise native invalid-origin/disconnect/retry controls')
    parser.add_argument('--server-connected',action='store_true',help='launch a real Library view and require feed-backed rendered Connected')
    parser.add_argument('--external-backend-origin',help='explicit owned loopback HTTP fixture behind logical https://aluminos.test')
    parser.add_argument('--server-inspect',action='store_true',help='inspect the actual native server snapshot in the live popup')
    parser.add_argument('--server-unavailable',action='store_true',help='require optional server API error isolation with a live desktop')
    parser.add_argument('--appearance-only',action='store_true',help='exercise theme controls without the window layout sequence')
    options=parser.parse_args()
    if options.server_connected and not options.external_backend_origin:raise ValueError('real owned backend required for Connected gate')
    if options.server_connected and options.target!='aarch64':raise ValueError('Connected pixel gate currently qualified for ARM only')
    if options.external_backend_origin and not options.server_connected:raise ValueError('external backend override requires the explicit Connected gate')
    if options.external_backend_origin:server.backend_origin(options.external_backend_origin)
    if options.gdb_preflight and not options.fatal_build13_gdb:raise ValueError('live GDB preflight requires explicit build13 diagnostic scope')
    if options.x86_stack_preflight and (options.target!='x86_64' or not options.mind_kvm_bundle):raise ValueError('x86 stack preflight requires explicit mind bundle')
    if options.fatal_build13_gdb and options.target!='aarch64':raise ValueError('build13 diagnostic addresses require ARM')
    if not 0<=options.cycles<=20:raise ValueError('choose zero to20 bounded repeat cycles')
    if options.alt_tab_controls:
        if (options.target!='aarch64' or options.mind_kvm_bundle or options.x86_stack_preflight
            or options.fatal_build13_gdb or options.gdb_preflight or options.cycles or options.appearance_only
            or options.server_controls or options.server_connected or options.server_inspect or options.server_unavailable
            or options.external_backend_origin):raise ValueError('AltTab gate is isolated ARM ShellInput only')
        if not options.alt_tab_contract or not options.alt_tab_contract_sha256:raise ValueError('reviewed AltTab contract required')
    elif options.alt_tab_contract or options.alt_tab_contract_sha256:raise ValueError('AltTab contract requires explicit gate')
    boot=options.boot.resolve();out=options.output.resolve()
    if options.alt_tab_controls:
        import shell_switching
        shell_switching.validate_contract(root,boot,options.alt_tab_contract.resolve(),options.alt_tab_contract_sha256)

    if options.fatal_build13_gdb:
        expected='f1e7fd94a2f7c09d160bf5dfc03ff6d0c251ae0d911fef5167f527184734ca59'
        if (boot/'image.sha256').read_text().splitlines()[0]!=expected+'  kernel':
            raise ValueError('build13 diagnostic addresses require exact frozen kernel manifest')
    if not any(out.is_relative_to(root/p) for p in ('target', 'artifacts')):
        raise ValueError('ignored output required')
    out.mkdir(parents=True, exist_ok=False)
    shutil.copyfile(__file__,out/'executed-helper.py')
    shutil.copyfile(root/'scripts/shell_replay.py',out/'executed-replay-contract.py')
    shutil.copyfile(root/'scripts/shell_timeout.py',out/'executed-timeout-contract.py')
    shutil.copyfile(root/'scripts/shell_stress.py',out/'executed-stress-contract.py')
    if options.alt_tab_controls:
        shutil.copyfile(root/'scripts/shell_switching.py',out/'executed-switching-contract.py')
        shutil.copyfile(options.alt_tab_contract,out/'alt-tab-contract.json')
    shutil.copyfile(root/'tests/shell-replay/mode_oracle.py',out/'executed-mode-oracle.py')
    shutil.copyfile(root/'tests/shell-workspace/oracle.py',out/'executed-workspace-oracle.py')
    shutil.copyfile(root/'tests/shell-workspace/server_oracle.py',out/'executed-server-oracle.py')
    shutil.copyfile(root/'tests/desktop-media/native_oracle.py',out/'executed-app-oracle.py')
    kvm_args,kvm_env=prepare_launch(boot,out,options.target,options.mind_kvm_bundle)
    x86_pixels=None
    if kvm_args is not None:
        x86_pixels=load('workspace_x86_pixels',root/'tests/x86-platform/workspace_pixels.py')
        shutil.copyfile(root/'tests/x86-platform/workspace_pixels.py',out/'executed-x86-pixels.py')
        x86_fault=load('workspace_x86_fault',root/'tests/x86-platform/workspace_fault.py')
        shutil.copyfile(root/'tests/x86-platform/workspace_fault.py',out/'executed-x86-fault.py')
    https = out/'https'
    (https/'ready').unlink(missing_ok=True)
    environment = dict(os.environ, PYTHONDONTWRITEBYTECODE='1')
    if kvm_args is not None:environment=kvm_env
    environment=server.fixture_environment(environment,options.external_backend_origin)
    if options.external_backend_origin:
        (out/'backend-fixture.json').write_text(json.dumps({'origin':options.external_backend_origin,'logical_origin':'https://aluminos.test','ownership':'caller-owned backend; code/assets/config/media provenance retained by supervisor'},indent=2)+'\n')
    host_fixture=out/'fixture-host.py'
    shutil.copyfile(root/'xtask/https_fixture.py',host_fixture)
    (out/'fixture-source.json').write_text(json.dumps({'source':str(root/'xtask/https_fixture.py'),'sha256':hashlib.sha256(host_fixture.read_bytes()).hexdigest()},indent=2)+'\n')
    fixture = process = None
    clock_gate=clock_module=None
    if kvm_args is not None:
        clock_module=load('workspace_clock_observer',root/'tests/x86-platform/clock_observer.py')
        shutil.copyfile(root/'tests/x86-platform/clock_observer.py',out/'executed-clock-observer.py')
        shutil.copyfile(root/'tests/x86-platform/clock_policy.py',out/'executed-clock-policy.py')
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
            args,original_gpu=initial_mode(args)
            (out/'initial-mode.json').write_text(json.dumps({'original_gpu':original_gpu,'fixture_initial':[1024,768],'policy':'explicit initial preference; later typed mode changes unchanged'},indent=2)+'\n')
            for i, arg in enumerate(args):
                if kvm_args is None and 'if=pflash' in arg and 'readonly=on' not in arg:
                    old = arg.split('file=', 1)[1]
                    shell_replay.firmware(boot,out/'VARS.fd',options.target)
                    args[i] = arg.replace(old, str(out/'VARS.fd'))
            with tempfile.TemporaryDirectory(prefix='aluminos-shell-input-') as sockets:
                qmp = Path(sockets)/'qmp';vnc=Path(sockets)/'vnc'
                args += ['-S', '-qmp', f'unix:{qmp},server=on,wait=off','-vnc',f'unix:{vnc}']
                (out/'argv.json').write_text(json.dumps(args, indent=2)+'\n')
                if clock_module is not None:
                    clock_gate=clock_module.ClockGate(out,args)
                    clock_gate.start() # Before serial file creation and owned VM spawn.
                with (out/'serial.log').open('wb') as serial, (out/'stderr.log').open('wb') as error:
                    if clock_gate is not None:clock_gate.ready()
                    process = subprocess.Popen(args, stdout=serial, stderr=error, cwd=out,env=kvm_env if kvm_args is not None else None)
                    if clock_gate is not None:clock_gate.bind(process.pid)
                    with mode.connect(qmp, process) as peer, (out/'qmp.jsonl').open('w') as transcript:
                        reader = peer.makefile('rb')
                        def receive():
                            value = json.loads(reader.readline()); transcript.write(json.dumps(value)+'\n'); transcript.flush(); return value
                        assert 'QMP' in receive()
                        def transport(name, arguments=None):
                            request = {'execute':name,'arguments':arguments or {},'id':name}
                            transcript.write(json.dumps({'send':request})+'\n'); transcript.flush()
                            peer.sendall(json.dumps(request).encode()+b'\n')
                            while True:
                                reply = receive()
                                if reply.get('id') == name:
                                    if 'error' in reply: raise RuntimeError(reply)
                                    return reply['return']
                        def call(name,arguments=None):
                            if name=='quit' and clock_gate is not None:
                                return clock_module.quit_and_reap(clock_gate.qualify,
                                    lambda:transport(name,arguments),lambda:process.wait(timeout=10),out/'clock-quit-reap.json')
                            return transport(name,arguments)
                        def text(): return (out/'serial.log').read_text(errors='replace')
                        def capture(name):
                            path = out/name; call('screendump', {'filename':str(path)})
                            header = path.read_bytes().split(b'\n',3)
                            assert header[0] == b'P6' and header[2] == b'255'
                            width,height = map(int,header[1].split()); assert len(header[3]) == width*height*3
                            return width,height,header[3]
                        def diagnose(name):
                            diagnostics={'stage':name,'serial_end':len(text()),'serial_tail':text()[-8192:],'alive':process.poll() is None,'argv':args,
                                'captures':[{'path':p.name,'bytes':p.stat().st_size} for p in sorted(out.glob('*.ppm'),key=lambda p:p.stat().st_mtime_ns)[-3:]]}
                            try:
                                diagnostics['status']=call('query-status')
                                cpus=call('query-cpus-fast');diagnostics['cpus']=cpus
                                diagnostics['registers']={str(cpu['cpu-index']):call('human-monitor-command',{'command-line':'info registers','cpu-index':cpu['cpu-index']}) for cpu in cpus}
                                threads={}
                                for cpu in cpus:
                                    tid=cpu['thread-id'];data={}
                                    for field in ('stat','status','wchan','schedstat','stack','cmdline'):
                                        try:data[field]=Path(f'/proc/{tid}/{field}').read_text().replace('\0',' ')
                                        except OSError as error:data[field]=repr(error)
                                    threads[str(tid)]=data
                                diagnostics['threads']=threads
                                diagnostics['process_status']=Path(f'/proc/{process.pid}/status').read_text()
                            except Exception as error:diagnostics['diagnostic_error']=repr(error)
                            if options.fatal_build13_gdb:
                                diagnostics['gdb']=shell_timeout.capture(call,sockets,out,diagnostics.get('registers',{}))
                            if kvm_args is not None:
                                diagnostics['x86_saved_stacks']=x86_fault.capture(call,diagnostics.get('registers',{}))
                            (out/'timeout-diagnostics.json').write_text(json.dumps(diagnostics,indent=2)+'\n')
                        stages={}
                        def wait(name, predicate, seconds=20):
                            deadline = time.monotonic()+seconds; attempt = 0
                            while True:
                                if options.alt_tab_controls:shell_switching.native_failure(text(),name,diagnose)
                                if 'TEST FAIL' in text() or 'VERIFICATION FAILED' in text():
                                    tail=text()[-3000:]
                                    try:diagnose(name)
                                    except BaseException as error:
                                        with (out/'native-failure-diagnostics.jsonl').open('a') as failures:
                                            failures.write(json.dumps({'stage':name,'native_error':tail,'diagnostic_error':repr(error)})+'\n')
                                    finally:raise RuntimeError(tail)
                                frame = capture(f'{name}-{attempt}.ppm'); attempt += 1
                                if options.alt_tab_controls:shell_switching.native_failure(text(),name,diagnose)
                                if 'TEST FAIL' in text() or 'VERIFICATION FAILED' in text():
                                    tail=text()[-3000:]
                                    try:diagnose(name)
                                    except BaseException as error:
                                        with (out/'native-failure-diagnostics.jsonl').open('a') as failures:
                                            failures.write(json.dumps({'stage':name,'native_error':tail,'diagnostic_error':repr(error)})+'\n')
                                    finally:raise RuntimeError(tail)
                                checked_serial=text()
                                try:value=predicate(frame,checked_serial)
                                except ValueError as error:
                                    with (out/'qualifier-rejections.jsonl').open('a') as rejected:rejected.write(json.dumps({'stage':name,'capture':attempt-1,'error':str(error)})+'\n')
                                    value=False
                                if value:
                                    stages[name]={'capture':f'{name}-{attempt-1}.ppm','serial_end':len(checked_serial)}
                                    (out/'stages.json').write_text(json.dumps(stages,indent=2)+'\n')
                                    return {**value,**stages[name]} if isinstance(value,dict) else frame
                                if time.monotonic()>deadline:
                                    diagnose(name)
                                    raise TimeoutError(name)
                                time.sleep(1)
                        def pixel(frame, x, y, rgb):
                            width,height,data = frame
                            return 0 <= x < width and 0 <= y < height and tuple(data[(y*width+x)*3:(y*width+x)*3+3]) == rgb
                        current=[1024,768]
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
                                if time.monotonic()>deadline:diagnose('guest pointer release admission');raise TimeoutError('guest pointer release admission')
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
                                if time.monotonic()>deadline:diagnose(f'actual editor focus {key}');raise TimeoutError(f'actual editor focus {key}')
                                time.sleep(.02)
                        def loaded(frame, serial, view):
                            return match_body(*frame,serial,view=view) and match_overlay(*frame,serial)
                        call('qmp_capabilities')
                        kvm=call('query-kvm')
                        if not kvm.get('enabled') or not kvm.get('present'): raise ValueError('actual KVM required')
                        (out/'kvm.json').write_text(json.dumps(kvm,indent=2)+'\n')
                        if kvm_args is not None:
                            (out/'kvm-preflight.json').write_text(json.dumps({'kvm':kvm,'pci':call('query-pci'),'cpus':call('query-cpus-fast')},indent=2)+'\n')
                        call('cont')
                        wait('panel',lambda f,s:'shell-start status=0' in s and match_overlay(*f,s),60)
                        wait('initial-browser',lambda f,s:loaded(f,s,1) and re.search(r'Shell browser document view=1 id=\d+:\d+ complete=true url=https://aluminos\.test/shell-input(?=\r?\n|$)',s) and pixel(f,950,132,(180,0,0)),45)
                        if options.server_connected:
                            requests=lambda:server.fixture_requests(out)
                            click(70,20)
                            wait('server-launcher',lambda f,s:match_overlay(*f,s,popup=True))
                            click(180,310)
                            def app_ready(frame,serial):
                                return (re.search(r'derp-native launch view=3 status=0 producer=1 app=\d+ reopen=false(?=\s|$)',serial)
                                    and native_app.launch_prerequisites(serial,requests(),3)
                                    and native_app.library_rows_rendered(*frame,requests())
                                    and match_body(*frame,serial,view=3) and match_overlay(*frame,serial))
                            wait('server-real-library',app_ready,60)
                            wait('server-real-feed',lambda f,s:server.connected_feed(s,requests(),3) and match_body(*f,s,view=3) and match_overlay(*f,s),30)
                            click(685,20)
                            def connected(frame,serial):
                                overlays=geometry.shell.proofs(serial,'overlay');width,height,pixels=frame
                                popup=overlays and any(x==650 and y==53 and w==360 and h>250 for x,y,w,h in overlays[-1][4])
                                green=sum(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])==(47,158,68) for y in range(105,160) for x in range(674,700))
                                return popup and green>=20 and server.connected_feed(serial,requests(),3) and match_overlay(*frame,serial,popup=True) and match_body(*frame,serial,view=3)
                            wait('server-feed-connected-snapshot',connected)
                            tap('esc');wait('server-connected-dismissed',lambda f,s:match_body(*f,s,view=3) and match_overlay(*f,s))
                            call('quit');assert process.wait(timeout=10)==0
                            (out/'result.json').write_text(json.dumps({'positive_external_connection':True,'actual_native_view':3,'in_os_hosting':False,'close_veto_acceptance':False,'stages':stages,'qemu_exit':0},indent=2)+'\n')
                            return
                        if options.gdb_preflight:
                            directory=out/'gdb-preflight';directory.mkdir()
                            registers={'0':call('human-monitor-command',{'command-line':'info registers','cpu-index':0})}
                            (directory/'hmp-registers.json').write_text(json.dumps(registers,indent=2)+'\n')
                            preflight=shell_timeout.capture(call,sockets,directory,registers)
                            if not preflight.get('attached_register_snapshot_and_detach'):
                                raise ValueError('live debugger remote registers/detach not proven; raw capture retained')
                            if call('query-status')['status']!='running':raise ValueError('guest did not resume after debugger detach')
                            # The fixture deliberately vetoes x on an empty editor.
                            edit(160,380,1);before=capture('gdb-resume-before.ppm');tap('c')
                            wait('gdb-resumed-physical-input',lambda f,s:loaded(f,s,1) and workspace.value_changed(before,f,[32,108,960,604]))
                            # Restore initial fixture state through the same physical editor.
                            edited=capture('gdb-resume-edited.ppm')
                            chord('ctrl','a');tap('backspace')
                            wait('gdb-preflight-input-cleared',lambda f,s:loaded(f,s,1) and workspace.value_changed(edited,f,[32,108,960,604]))
                        if options.x86_stack_preflight:
                            proof=x86_fault.preflight(call)
                            (out/'x86-stack-preflight.json').write_text(json.dumps(proof,indent=2)+'\n')
                            edit(160,344,1);before=capture('x86-resume-before.ppm');tap('c')
                            wait('x86-stack-resume-input',lambda f,s:loaded(f,s,1) and workspace.value_changed(before,f,[0,76,1024,692]))
                            before=capture('x86-resume-before-clear.ppm');chord('ctrl','a');tap('backspace')
                            wait('x86-stack-resume-clear',lambda f,s:loaded(f,s,1) and workspace.value_changed(before,f,[0,76,1024,692]))
                        if options.server_inspect or options.server_controls:
                            if x86_pixels is not None:
                                initial=capture('server-action-controls.ppm')
                                if not match_overlay(*initial,text()):raise ValueError('current native overlay required')
                                actions=x86_pixels.default_dark_actions(initial)
                                (out/'action-controls.json').write_text(json.dumps(actions,indent=2)+'\n')
                                click(*actions['server'])
                            else:click(685,20)
                            def server_ready(frame,serial):
                                overlays=geometry.shell.proofs(serial,'overlay')
                                popup=overlays and any(x==650 and y==53 and w==360 and h>250 for x,y,w,h in overlays[-1][4])
                                width,height,pixels=frame
                                amber=sum(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])==(217,152,32) for y in range(105,160) for x in range(674,700))
                                return popup and amber>=20 and match_overlay(*frame,serial,popup=True) and match_body(*frame,serial,view=1)
                            wait('server-native-snapshot',server_ready)
                            if options.server_controls:
                                edit(800,225,2);chord('ctrl','a')
                                for char in 'http://127.0.0.1':
                                    if char==':':chord('shift','semicolon')
                                    else:tap({'/':'slash','.':'dot'}.get(char,char))
                                tap('ret')
                                def status(frame,serial,color,error=False):
                                    overlays=geometry.shell.proofs(serial,'overlay');width,height,pixels=frame
                                    popup=overlays and any(x==650 and y==53 and w==360 and h>250 for x,y,w,h in overlays[-1][4])
                                    dot=sum(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])==color for y in range(105,160) for x in range(674,700))
                                    red=sum(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])==(255,101,104) for y in range(160,min(650,height)) for x in range(674,678))
                                    return popup and dot>=20 and (not error or red>=20) and match_overlay(*frame,serial,popup=True) and match_body(*frame,serial,view=1)
                                wait('server-invalid-origin-rejected',lambda f,s:status(f,s,(217,152,32),True))
                                click(780,343)
                                wait('server-disconnected',lambda f,s:status(f,s,(129,147,173)))
                                click(700,343)
                                wait('server-retry-connecting',lambda f,s:status(f,s,(217,152,32)))
                                tap('esc');wait('server-controls-dismissed',lambda f,s:match_body(*f,s,view=1) and match_overlay(*f,s))
                            call('quit');assert process.wait(timeout=10)==0
                            (out/'result.json').write_text(json.dumps({'actual_native_snapshot':'connecting','native_controls_exercised':options.server_controls,'positive_external_connection':False,'stages':stages,'qemu_exit':0},indent=2)+'\n')
                            return
                        if options.server_unavailable:
                            click(685,20)
                            def unavailable(frame,serial):
                                overlays=geometry.shell.proofs(serial,'overlay')
                                popup=overlays and any(x==650 and y==53 and w==360 and h>250 for x,y,w,h in overlays[-1][4])
                                width,height,pixels=frame
                                ink=sum(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])==(255,101,104) for y in range(100,min(700,height)) for x in range(674,678))
                                return popup and ink>=20 and match_overlay(*frame,serial,popup=True) and match_body(*frame,serial,view=1)
                            wait('server-unavailable-desktop-live',unavailable)
                            tap('esc');wait('server-dismissed',lambda f,s:match_overlay(*f,s) and match_body(*f,s,view=1))
                            call('quit');assert process.wait(timeout=10)==0
                            (out/'result.json').write_text(json.dumps({'optional_server_unavailable':True,'desktop_survives':True,'stages':stages,'qemu_exit':0},indent=2)+'\n')
                            return
                        def appearance():
                            click(70,20)
                            wait('appearance-open',lambda f,s:match_overlay(*f,s,popup=True))
                            capture('appearance-controls.ppm')
                            backgrounds={'caffeine-dark':(28,25,23),'caffeine-light':(245,244,242),'caffeine-light-final':(245,244,242),'cosmic-light':(240,239,248),'cosmic-dark':(26,26,42),'default-dark':(24,24,24),'default-light':(248,247,244)}
                            def choose(name,x,y,panel,ink):
                                offset=len(text());click(x,y)
                                wait(name,lambda f,s:match_overlay(*f,s[offset:],popup=True)
                                    and pixel(f,1000,10,panel) and (x86_pixels.launcher_text(f,ink,backgrounds[name]) if x86_pixels is not None else workspace.launcher_text(f,ink)))
                            choose('caffeine-dark',180,493,(41,37,36),(245,240,235))
                            choose('caffeine-light',180,558,(250,250,249),(26,24,22))
                            choose('cosmic-light',280,493,(250,250,255),(37,37,72))
                            choose('cosmic-dark',80,558,(37,37,64),(232,232,248))
                            choose('default-dark',80,493,(40,40,40),(248,248,248))
                            choose('default-light',180,558,(255,255,255),(18,18,18))
                            choose('caffeine-light-final',180,493,(250,250,249),(26,24,22))
                            tap('esc')
                            wait('escape-dismiss',lambda f,s:match_overlay(*f,s) and pixel(f,10,740,(245,244,242))
                                and not any(40<=r[1]<100 and r[3]>80 for r in geometry.shell.proofs(s,'overlay')[-1][4]))
                        if options.appearance_only:
                            appearance()
                            call('quit');assert process.wait(timeout=10)==0
                            (out/'result.json').write_text(json.dumps({'theme':'caffeine-light','stages':stages,'qemu_exit':0},indent=2)+'\n')
                            return
                        primary = geometry.content(text(), capture('primary-reference.ppm'), 1)
                        # Copy the actual URL through the single native clipboard.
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
                        secondary = geometry.content(text(), capture('secondary-reference.ppm'), 3)
                        resize_anchors={}
                        def placed(frame,serial,view,expected,color):
                            return workspace.placed(serial,frame,view,expected,color,resize_anchors.get(view,0))
                        def focus_task(label,task_x,view,admitted):
                            windows=shell_stress.window_bindings(text())
                            if view not in windows:raise ValueError('observed native view/window binding required')
                            (out/'native-window-bindings.json').write_text(json.dumps(windows,indent=2)+'\n')
                            shell_stress.activate_task(label,task_x,view,windows[view],
                                text=text,click=click,wait=wait,admitted=admitted)
                            return windows[view]
                        def edit_target(label,x,y,view):
                            prior=text();windows=shell_stress.window_bindings(prior)
                            if view not in windows:raise ValueError('observed native view/window binding required')
                            editors[(x,y,view)]=shell_stress.focus_editor(label,x,y,view,windows[view],
                                text=text,click=click,wait=wait,admitted=lambda f,s:loaded(f,s,view))
                            return windows[view]
                        result={'primary_content':primary,'secondary_content':secondary,'stages':stages}
                        # Real title movement and corner resize precede layout changes.
                        x,y,w,h=secondary
                        point(x+16,y-18);button(True);point(x+36,y+2);button(False)
                        moved=[x+20,y+20,w,h]
                        wait('moved',lambda f,s:placed(f,s,3,moved,(100,160,60)))
                        x,y,w,h=moved
                        point(x+w-6,y+h-6);button(True);point(x+w+14,y+h+14);button(False)
                        resized=[x,y,w+20,h+20]
                        wait('resized',lambda f,s:placed(f,s,3,resized,(100,160,60)))
                        x,y,w,h=resized
                        click(x+w-53,y-18)
                        wait('maximized',lambda f,s:placed(f,s,3,[0,76,1024,692],(100,160,60)))
                        click(971,58)
                        wait('restored',lambda f,s:placed(f,s,3,resized,(100,160,60)))
                        resize_anchors.update({1:len(text()),3:len(text())})
                        click(760,20)
                        def tiled(frame,serial):
                            return (placed(frame,serial,1,[0,76,512,692],(180,0,0))
                                and placed(frame,serial,3,[512,76,512,692],(100,160,60)))
                        wait('tiled-simultaneous',tiled)
                        # Independent content remains interactive in both tiles.
                        edit(120,344,1);tap('r')
                        wait('primary-tile-input',lambda f,s:placed(f,s,1,[0,76,512,692],(100,160,60)) and placed(f,s,3,[512,76,512,692],(100,160,60)))
                        edit(630,344,3);tap('s')
                        wait('secondary-tile-input',lambda f,s:placed(f,s,1,[0,76,512,692],(100,160,60)) and placed(f,s,3,[512,76,512,692],(32,160,144)))
                        restore_start=len(text());resize_anchors.update({1:restore_start,3:restore_start})
                        click(875,20)
                        wait('floating-geometry',lambda f,s:re.search(r'shell-bounds id=1 x=32 y=72 width=960 height=640',s[restore_start:]) and re.search(r'shell-bounds id=2 x=68 y=92 width=820 height=580',s[restore_start:]))
                        focus_task('floating-restored',420,3,lambda f,s:match_body(*f,s,view=1) and pixel(f,950,132,(100,160,60)) and placed(f,s,3,resized,(32,160,144)))
                        focus_task('primary-floating-focused',200,1,lambda f,s:loaded(f,s,1))
                        edit_target('primary-floating-editor',160,380,1);tap('s')
                        wait('primary-floating-input',lambda f,s:match_body(*f,s,view=1) and pixel(f,950,132,(32,160,144)) and match_overlay(*f,s))
                        focus_task('secondary-floating-focused',420,3,lambda f,s:loaded(f,s,3))
                        edit_target('secondary-floating-editor',160,380,3);tap('b')
                        wait('secondary-floating-input',lambda f,s:placed(f,s,3,resized,(32,160,144))
                            and pixel(f,resized[0]+resized[2]-40,resized[1]+72,(32,160,144)))
                        def repeat_input(label,x,y,view,body,admitted):
                            window=edit_target(label+'-editor',x,y,view)
                            shell_stress.bounded_input(label,view,editors[(x,y,view)],window,body,
                                text=text,capture=capture,chord=chord,tap=tap,wait=wait,
                                admitted=admitted,changed=workspace.value_changed)
                        switching_replay=None
                        if options.alt_tab_controls:
                            bindings=shell_stress.window_bindings(text())
                            switching_views={view:(bindings[view],editors[(160,380,view)],body) for view,body in ((1,primary),(3,resized))}
                            def switching_loaded(frame,serial,view):
                                return loaded(frame,serial,view) and geometry.content(serial,frame,view)==list(switching_views[view][2])
                            switching_replay=shell_switching.Replay(switching_views,text=text,key=key,tap=tap,chord=chord,
                                point=point,wait=wait,capture=capture,admitted=switching_loaded,changed=workspace.value_changed)
                            result['alt_tab']=switching_replay.run(1,3)
                        for cycle in range(options.cycles):
                            label=f'cycle-{cycle+1}'
                            resize_anchors.update({1:len(text()),3:len(text())});click(760,20)
                            wait(label+'-tiled',lambda f,s:placed(f,s,1,[0,76,512,692],(32,160,144)) and placed(f,s,3,[512,76,512,692],(32,160,144)))
                            for view,point_x,body in ((1,120,[0,76,512,692]),(3,630,[512,76,512,692])):
                                repeat_input(label+f'-tile{view}',point_x,344,view,body,
                                    lambda f,s:placed(f,s,view,body,(32,160,144)))
                            restore_start=len(text());resize_anchors.update({1:restore_start,3:restore_start});click(875,20)
                            wait(label+'-restore-admitted',lambda f,s:re.search(r'shell-bounds id=1 x=32 y=72 width=960 height=640',s[restore_start:]) and re.search(r'shell-bounds id=2 x=68 y=92 width=820 height=580',s[restore_start:]))
                            focus_task(label+'-restored',420,3,lambda f,s:placed(f,s,3,resized,(32,160,144)) and match_body(*f,s,view=1) and pixel(f,950,132,(32,160,144)))
                            for view,task_x,body in ((1,200,primary),(3,420,resized)):
                                focus_task(label+f'-float{view}-focused',task_x,view,lambda f,s:loaded(f,s,view))
                                repeat_input(label+f'-float{view}',160,380,view,body,
                                    lambda f,s:match_body(*f,s,view=view) and match_overlay(*f,s))
                        result['additional_cycles']=options.cycles
                        result['stability_scope']='bounded nonreproduction only; historical guest07 remains open'
                        if not options.alt_tab_controls:appearance()
                        x,y,w,h=resized;click(x+w-20,y-18)
                        wait('secondary-closed',lambda f,s:nav.retired(s,3) and geometry.content(s,f,1)==primary and pixel(f,950,132,(32,160,144)))
                        # Reopen uses ordinary launcher admission and a fresh native view.
                        chord('ctrl','l');wait('copy-reopen-address',selected);chord('ctrl','c')
                        click(70,20);wait('reopen-launcher',lambda f,s:match_overlay(*f,s,popup=True))
                        edit(160,398,2);chord('ctrl','a');chord('ctrl','v');tap('ret')
                        wait('reopened-new-view',lambda f,s:'view=4 status=0' in s and loaded(f,s,4) and pixel(f,806,132,(180,0,0)),40)
                        if switching_replay is not None:
                            edit(160,380,4)
                            bindings=shell_stress.window_bindings(text())
                            reopened_body=geometry.content(text(),capture('alt-reopened-reference.ppm'),4)
                            result['alt_tab_reopen']=switching_replay.reopened(1,switching_replay.views[3],4,
                                (bindings[4],editors[(160,380,4)],reopened_body))
                        call('quit');assert process.wait(timeout=10)==0
                        result.update(qemu_exit=0,live_simultaneous_views=True,theme='caffeine-light',secondary_retired=True,reopened_view=4)
                        if options.alt_tab_controls:
                            result.pop('theme',None);result.pop('stability_scope',None)
                            result['scope']='bounded two-browser native AltTab physical gate; no general stability qualification'
                        (out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
    finally:
        if clock_module is not None:
            clock_module.close_owned(process,fixture,clock_gate,out/'owned-cleanup.json',sys.exc_info()[0] is not None)
        else:
            if process is not None and process.poll() is None: process.kill(); process.wait()
            if fixture is not None and fixture.poll() is None: fixture.terminate(); fixture.wait(timeout=5)


if __name__ == '__main__': main()
