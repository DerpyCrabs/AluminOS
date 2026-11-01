#!/usr/bin/env python3
"""One explicitly prepared ARM native Library guest; no outside app backend.

Preparation starts no VM. Run only the reviewed prepared capsule. Physical
selector, real local HTTP receipts, current source/body/overlay pixels and full
retirement/reopen are separate required evidence; no draft-only save claim.
"""
import argparse,importlib.util,json,os,re,shutil,ssl,subprocess,sys,tempfile,time,hashlib
from pathlib import Path
sys.dont_write_bytecode=True
ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
inputs=load('native_host_inputs',ROOT/'apps/derp/native_host_inputs.py');receipt=load('native_host_oracle',ROOT/'apps/derp/native_host_oracle.py');platform=load('native_platform',ROOT/'apps/derp/native_platform.py');shell=load('native_shell_oracle',ROOT/'scripts/shell_oracle.py');mode=load('native_qmp',ROOT/'scripts/test-gpu-mode.py');ppm=load('native_ppm',ROOT/'tests/desktop-ux/oracle.py');native=load('native_app_oracle',ROOT/'apps/derp/native_oracle.py');image=load('native_image_oracle',ROOT/'apps/derp/image_oracle.py');files=load('native_file_gate',ROOT/'apps/derp/native_file_gate.py')
def image_point(frame,driver,view,icon_row):
    # Files uses the same fresh normal-listing gate as every measured row.
    return driver.row(view,driver.names(''),'arm-colors.png')if driver is not None else(200,icon_row(frame,'image'))

def review_native_selection(out,capture,text,popup,alive,deadline):
    # A changed crop is only a candidate. Inspection may observe Connecting;
    # refresh through the same peer without replaying input or renewing time.
    sequence=0;reviewed=out/'selection-committed-reviewed.json';refresh=out/'selection-committed-refresh.json'
    window={'started_ns':time.monotonic_ns(),'deadline_ns':int(deadline*1_000_000_000)};window_path=out/'selection-committed-review-window.json';window_path.write_text(json.dumps(window,indent=2)+'\n')
    while True:
        if not alive()or time.monotonic()>=deadline:raise TimeoutError('actual committed native selection review')
        name=f'selection-committed-inspection-{sequence:02}.ppm';frame=capture(name);serial=text()
        if not popup(frame,serial):raise ValueError('selection review lacks current popup ownership/raster')
        checkpoint={'capture':name,'inspection_sequence':sequence,'sha256':inputs.sha(out/name),'serial_end':len(serial)}
        raw=json.dumps(checkpoint,indent=2)+'\n'
        (out/f'selection-committed-checkpoint-{sequence:02}.json').write_text(raw);(out/'selection-committed-checkpoint.json').write_text(raw)
        while not reviewed.exists()and not refresh.exists():
            if not alive()or time.monotonic()>=deadline:raise TimeoutError('actual committed native selection review')
            time.sleep(.1)
        if not alive()or time.monotonic()>=deadline:raise TimeoutError('actual committed native selection review')
        identity={key:checkpoint[key]for key in ('capture','inspection_sequence','sha256')}
        if reviewed.exists():
            record=json.loads(reviewed.read_text(),object_pairs_hook=inputs.bundle.closed_object)
            if refresh.exists()or type(record.get('inspection_sequence'))is not int or record.get('switching')is not False or record!={**identity,'selected':'In AluminOS','switching':False}:raise ValueError('native popup selection not committed/rendered')
            window['accepted_ns']=time.monotonic_ns()
            if window['accepted_ns']>=window['deadline_ns']:raise TimeoutError('actual committed native selection review')
            window_path.write_text(json.dumps(window,indent=2)+'\n');return checkpoint
        record=json.loads(refresh.read_text(),object_pairs_hook=inputs.bundle.closed_object)
        if type(record.get('inspection_sequence'))is not int or record!=identity:raise ValueError('stale native selection refresh')
        refresh.rename(out/f'selection-committed-refresh-{sequence:02}.json');sequence+=1

def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('output',type=Path);parser.add_argument('--invocation',type=Path);parser.add_argument('--template',type=Path);parser.add_argument('--kernel-sha256');parser.add_argument('--candidate',help='explicit closed ARM candidate id@sha256 for preparation only');parser.add_argument('--workflow',choices=('basic','files'));parser.add_argument('--data-receipt',type=Path);parser.add_argument('--data-sha256');parser.add_argument('--host-manifest',type=Path);parser.add_argument('--host-sha256');parser.add_argument('--prepared-sha256');parser.add_argument('--prepare-only',action='store_true');parser.add_argument('--run-prepared',action='store_true');a=parser.parse_args();out=a.output.absolute()
    if a.prepare_only==a.run_prepared:parser.error('choose preparation only or run the reviewed prepared capsule')
    if a.prepare_only:
        if not all((a.invocation,a.template,a.kernel_sha256)):parser.error('preparation requires explicit invocation/template/kernel SHA256')
        inputs.prepare(a.invocation,a.template,out,a.kernel_sha256,candidate_selector=a.candidate,workflow=a.workflow or "basic",data_receipt=a.data_receipt,data_sha=a.data_sha256,host_manifest=a.host_manifest,host_sha=a.host_sha256);return
    if any((a.invocation,a.template,a.kernel_sha256,a.candidate,a.workflow,a.data_receipt,a.data_sha256,a.host_manifest,a.host_sha256)):parser.error('run consumes only the reviewed prepared capsule')
    if os.uname().machine!='aarch64':raise ValueError('assigned ARM KVM required')
    if not any(out.is_relative_to(ROOT/name) for name in ('target','artifacts')):raise ValueError('owned ignored capsule required')
    if not re.fullmatch('[0-9a-f]{64}',a.prepared_sha256 or ''):parser.error('run requires the reviewed prepared.json SHA256')
    inputs.verify(out/'prepared.json',a.prepared_sha256)
    document=json.loads((out/'prepared.json').read_text());workflow=inputs.prepared_workflow(out,document);fat=out/'fat';file_geometry=None
    if workflow['workflow']=='files':file_geometry=files.geometry.authenticate(Path(workflow['host']['ui']['assets']),Path(workflow['host']['ui']['manifest']),Path(document['invocation'])/'source')
    if document['guest_started'] or (out/'result.json').exists():raise ValueError('one fresh prepared run required')
    if inputs.inventory(fat)!=document['image']:raise ValueError('prepared image changed')
    inputs.verify(Path(__file__).with_name('native_host_inputs.py'),document['preparer_sha256']);inputs.verify(out/'fixture.py',document['fixture_sha256'])
    args=document['argv'];platform.validate_replay('aarch64',args);inputs.verify(Path(args[0]),document['qemu_sha256'])
    contract=dict(line.split('=',1) for line in (fat/'launch-contract').read_text().splitlines() if '=' in line)
    for arg in args:
        if 'if=pflash' in arg and 'readonly=on' in arg:inputs.verify(Path(arg.split('file=',1)[1]),contract['aavmf-code-sha256'])
    inputs.verify(Path(args[args.index('-L')+1])/'vgabios-ramfb.bin',contract['ramfb-legacy-rom-sha256']);inputs.verify(out/'VARS.fd',contract['aavmf-pristine-vars-sha256'])
    inputs.verify(Path(document['environment']['LD_LIBRARY_PATH'])/'libslirp.so.0.4.0',contract['libslirp-sha256'])
    now=int(time.time());old=int.from_bytes((fat/'boot-time').read_bytes(),'little')
    for name in ('server.pem','ca.pem'):
        certificate=ssl._ssl._test_decode_cert(str(out/'https'/name))
        if not ssl.cert_time_to_seconds(certificate['notBefore'])<=now<ssl.cert_time_to_seconds(certificate['notAfter']):raise ValueError('fixture certificate outside actual validity')
    if ssl.PEM_cert_to_DER_cert((out/'https/ca.pem').read_text())!=(fat/'https-root.der').read_bytes():raise ValueError('native trust root mismatch')
    inputs.claim_run(out,a.prepared_sha256)
    inputs.freeze_helpers(out,[Path(__file__),*[Path(module.__file__)for module in (inputs,inputs.bundle,receipt,platform,shell,mode,mode._firmware,ppm,native,image,files,files.geometry)]])
    (fat/'boot-time').chmod(0o600);(fat/'boot-time').write_bytes(now.to_bytes(8,'little'));(out/'clock-provenance.json').write_text(json.dumps({'original':old,'prelaunch':now,'only_scalar_changed':True},indent=2)+'\n')
    document['guest_started']=True;(out/'run-inputs.json').write_text(json.dumps(document,indent=2)+'\n');shutil.copyfile(__file__,out/'executed-harness.py')
    env=dict(os.environ,**document['environment'])
    for key in ('ALUMINOS_DERP_ORIGIN','ALUMINOS_APP_SERVER'):env.pop(key,None)
    result={'workflow':workflow['workflow'],'native_library':False,'native_feed_connected':False,'native_save_receipt':False,'exact_replacement_content_verified':False,'native_reopen':False,'native_image':False,'full_backend_parity':False,'gc_stability_acceptance':False};server=process=None;start=time.monotonic();run_deadline=start+workflow['max_run_seconds']if 'max_run_seconds'in workflow else None;stages={}
    try:
        with (out/'fixture.log').open('wb')as log:server=subprocess.Popen([sys.executable,str(out/'fixture.py'),'serve_browser',str(out/'https')],env=env,stdout=log,stderr=subprocess.STDOUT)
        deadline=files.bounded_deadline(time.monotonic(),5,run_deadline)
        while not (out/'https/ready').exists():
            if server.poll()is not None or time.monotonic()>deadline:raise RuntimeError('private primary fixture readiness failed')
            time.sleep(.02)
        if (out/'https/ready').read_text()!=str(server.pid)+'\n':raise ValueError('fixture identity differs')
        with tempfile.TemporaryDirectory(prefix='derp-native-host-')as sockets:
            qmp=Path(sockets)/'qmp';args=args+['-S','-qmp',f'unix:{qmp},server=on,wait=off'];(out/'argv.json').write_text(json.dumps(args,indent=2)+'\n')
            with (out/'serial.log').open('wb')as serial,(out/'stderr.log').open('wb')as error:process=subprocess.Popen(args,cwd=out,env=env,stdout=serial,stderr=error)
            with mode.connect(qmp,process)as peer,(out/'qmp.jsonl').open('w')as transcript,files.failure_diagnostics(out,lambda:call):
                reader=peer.makefile('rb');sequence=0
                def receive():
                    raw=reader.readline()
                    if not raw:raise RuntimeError('QMP disconnected')
                    value=json.loads(raw);transcript.write(json.dumps(value)+'\n');transcript.flush();return value
                if 'QMP'not in receive():raise ValueError('QMP greeting missing')
                def call(name,arguments=None):
                    nonlocal sequence
                    sequence+=1;request={'execute':name,'arguments':arguments or {},'id':sequence};transcript.write(json.dumps({'send':request})+'\n');transcript.flush();peer.sendall(json.dumps(request).encode()+b'\n')
                    while True:
                        value=receive()
                        if value.get('id')==sequence:
                            if 'error'in value:raise RuntimeError(value)
                            return value['return']
                def text():return (out/'serial.log').read_text(errors='replace')
                observations={};observation={};last_completed={};physical_keys=[]
                def capture(name):
                    started=time.monotonic_ns();path=out/name;call('screendump',{'filename':str(path)});frame=ppm.parse_ppm(path.read_bytes())
                    record={'capture':name,'started_ns':started,'finished_ns':time.monotonic_ns(),'width':frame[0],'height':frame[1],'rgb_sha256':hashlib.sha256(frame[2]).hexdigest()};observations[name]=record;observation.clear();observation.update(record);(out/'capture-metadata.json').write_text(json.dumps(observations,indent=2)+'\n');return frame
                def loaded(frame,s,view):
                    if not(frame[:2]==(1024,768)and platform.display_ready(*frame[:2],s)and (shell.match_body(*frame,s,view=view)if file_geometry is None else files.current_body(frame,s,view,shell))and receipt.popup_ready(frame,s,None,0,shell)):return False
                    if file_geometry is None:return True
                    if not files.current_body(frame,s,view,shell):return False
                    if view<3:return True
                    try:return file_geometry.body(frame,s,view,shell,receipt)is not None
                    except ValueError:return False
                def wait(name,predicate,timeout=25):
                    deadline=files.bounded_deadline(time.monotonic(),timeout,run_deadline);attempt=0
                    while True:
                        if process.poll()is not None or 'TEST FAIL'in text()or 'VERIFICATION FAILED'in text():raise RuntimeError(name+': actual guest failed')
                        if run_deadline is not None and time.monotonic()>=run_deadline:raise TimeoutError('native workflow total deadline')
                        frame=capture(f'{name}-{attempt:03}.ppm');attempt+=1
                        if run_deadline is not None and time.monotonic()>=run_deadline:raise TimeoutError('native workflow total deadline')
                        s=text();value=predicate(frame,s)
                        if value:stages[name]={'capture':f'{name}-{attempt-1:03}.ppm','serial_end':len(s),'capture_started_ns':observation['started_ns']};(out/'stages.json').write_text(json.dumps(stages,indent=2)+'\n');return frame
                        if time.monotonic()>deadline:
                            (out/'timeout.json').write_text(json.dumps({'stage':name,'status':call('query-status'),'registers':call('human-monitor-command',{'command-line':'info registers'}),'serial_tail':s[-8192:]},indent=2)+'\n');raise TimeoutError(name)
                        time.sleep(.3)
                def click(x,y):
                    if run_deadline is not None and time.monotonic()>=run_deadline:raise TimeoutError('native workflow total deadline')
                    px,py=platform.pointer(x,y,1024,768);call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':px}},{'type':'abs','data':{'axis':'y','value':py}}]})
                    ids=[sequence]
                    for down in (True,False):
                        call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]});ids.append(sequence)
                    return ids
                def point(x,y):
                    if run_deadline is not None and time.monotonic()>=run_deadline:raise TimeoutError('native workflow total deadline')
                    px,py=platform.pointer(x,y,1024,768);call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':px}},{'type':'abs','data':{'axis':'y','value':py}}]})
                    return sequence
                def press(code,down,view=None):
                    if run_deadline is not None and time.monotonic()>=run_deadline:raise TimeoutError('native workflow total deadline')
                    sent=time.monotonic_ns();after=len(text());call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':code}}}]});qmp_id=sequence
                    if view is None:return
                    deadline=files.bounded_deadline(time.monotonic(),5,run_deadline)
                    while receipt.key_completed(text(),view,code,down,after=after)is None:
                        if process.poll()is not None or 'TEST FAIL'in text()or time.monotonic()>deadline:raise TimeoutError(f'exact physical transition view={view} code={code} down={down}')
                        time.sleep(.02)
                    token=receipt.key_completed(text(),view,code,down,after=after);seen=time.monotonic_ns();last_completed[view]=seen;edge={'view':view,'code':code,'down':down,'token':token,'sent_ns':sent,'completed_seen_ns':seen,'serial_after':after,'qmp_id':qmp_id};physical_keys.append(edge);(out/'physical-keys.json').write_text(json.dumps(physical_keys,indent=2)+'\n');return edge
                def tap(code,view=None):press(code,True,view);press(code,False,view)
                def chord(*codes,view=None):
                    for code in codes:press(code,True,view)
                    for code in reversed(codes):press(code,False,view)
                actions={}
                def anchor(name):
                    position=len(text());actions[name]=position;(out/'actions.json').write_text(json.dumps(actions,indent=2)+'\n');return position
                def popup(frame,serial,kind,after,overlay_after=None):return receipt.popup_ready(frame,serial,kind,after,shell,overlay_after=overlay_after)
                def icon_row(frame,kind):
                    w,h,pixels=frame;ys=[]
                    for y in range(180,min(500,h)):
                        count=sum((r<80 and g>120 and b<130)if kind=='image'else(r<80 and g>100 and b>130)for x in range(64,90)for r,g,b in [pixels[(y*w+x)*3:(y*w+x)*3+3]])
                        if count>=3:ys.append(y)
                    groups=[]
                    for y in ys:
                        if not groups or y>groups[-1][-1]+1:groups.append([y])
                        else:groups[-1].append(y)
                    groups=[group for group in groups if len(group)>=5];return (groups[0][0]+groups[0][-1])//2 if groups else None
                def crop(frame):
                    w,h,p=frame;return b''.join(p[(y*w+60)*3:(y*w+350)*3]for y in range(176,198))
                def close(view):
                    regions=next(regions for identity,_,_,_,regions in reversed(shell.proofs(text()))if identity==view);x,y,w,h=native.body_region_bounds(regions);click(x+w-18,y-18);wait(f'retired-{view}',lambda f,s:receipt.retired(s,view)and loaded(f,s,3))
                call('qmp_capabilities');kvm=call('query-kvm');assert kvm.get('enabled')and kvm.get('present');(out/'kvm.json').write_text(json.dumps(kvm)+'\n');call('cont')
                deadline=files.bounded_deadline(time.monotonic(),60,run_deadline)
                while 'shell-start status=0'not in text():
                    if process.poll()is not None or 'TEST FAIL'in text()or time.monotonic()>deadline:raise RuntimeError('actual native shell startup failed')
                    time.sleep(.1)
                wait('primary',lambda f,s:loaded(f,s,1)and 'url=https://aluminos.test/shell-input'in s,45)
                if 'derp-local installed frontend-manifest='not in text()or f"library-files={workflow.get('library_files',3)}"not in text():raise ValueError('actual populated native installation missing')
                server_open=anchor('server-open');click(685,20);wait('server-before',lambda f,s:popup(f,s,'server',server_open))
                # The first real enabled-button capture must be inspected before
                # selecting. This host-only checkpoint injects no guest script.
                selection_capture=out/stages['server-before']['capture'];selection_sha=inputs.sha(selection_capture)
                (out/'selection-checkpoint.json').write_text(json.dumps({'capture':str(selection_capture),'sha256':selection_sha,'point':[720,388]},indent=2)+'\n');deadline=files.bounded_deadline(time.monotonic(),60,run_deadline)
                while not (out/'selection-reviewed.json').exists():
                    if process.poll()is not None or 'TEST FAIL'in text()or time.monotonic()>deadline:raise TimeoutError('actual enabled In AluminOS capture review')
                    time.sleep(.2)
                reviewed=json.loads((out/'selection-reviewed.json').read_text())
                if reviewed!={'sha256':selection_sha,'button_text':'In AluminOS','enabled':True,'point':[720,388]}:raise ValueError('actual enabled native choice capture not reviewed')
                before_selection=capture('selected-before-click.ppm')
                def selection_pixels(frame):
                    width,height,pixels=frame;return b''.join(pixels[(y*width+674)*3:(y*width+982)*3]for y in range(150,184))
                selected_action=anchor('select-in-os');click(720,388)
                wait('native-selection',lambda f,s:popup(f,s,'server',server_open,selected_action)and selection_pixels(f)!=selection_pixels(before_selection))
                if workflow['workflow']=='files':
                    checkpoint=review_native_selection(out,capture,text,lambda f,s:popup(f,s,'server',server_open,selected_action),lambda:process.poll()is None and 'TEST FAIL'not in text(),files.bounded_deadline(time.monotonic(),60,run_deadline))
                    stages['native-selection']={'capture':checkpoint['capture'],'serial_end':checkpoint['serial_end'],'capture_started_ns':observations[checkpoint['capture']]['started_ns']};(out/'stages.json').write_text(json.dumps(stages,indent=2)+'\n')
                else:
                    selected_capture=out/stages['native-selection']['capture'];selected_sha=inputs.sha(selected_capture);(out/'selection-committed-checkpoint.json').write_text(json.dumps({'capture':str(selected_capture),'sha256':selected_sha},indent=2)+'\n');deadline=files.bounded_deadline(time.monotonic(),60,run_deadline)
                    while not (out/'selection-committed-reviewed.json').exists():
                        if process.poll()is not None or 'TEST FAIL'in text()or time.monotonic()>deadline:raise TimeoutError('actual committed native selection review')
                        time.sleep(.2)
                    if json.loads((out/'selection-committed-reviewed.json').read_text())!={'sha256':selected_sha,'selected':'In AluminOS','switching':False}:raise ValueError('native popup selection not committed/rendered')
                dismissed_action=anchor('server-dismiss');tap('esc');wait('native-selected-dismissed',lambda f,s:popup(f,s,None,dismissed_action)and loaded(f,s,1))
                launcher_open=anchor('launcher-open');click(85,20);wait('launcher',lambda f,s:popup(f,s,'launcher',launcher_open));click(180,310)
                frame=wait('native-library',lambda f,s:native.ready_for_view(s,3)and receipt.response(s,'GET','/api/config')and receipt.response(s,'GET','/api/files?virtual_browser=true&dir=&offset=0')and loaded(f,s,3)and icon_row(f,'text')and icon_row(f,'image'),45);result['native_library']=True
                library_baseline=files.geometry.background(frame,files.geometry.BODY)if file_geometry is not None else None
                wait('native-feed',lambda f,s:receipt.feed(s,3)and loaded(f,s,3));connected_open=anchor('connected-server-open');click(685,20)
                def green(frame,s):
                    w,h,p=frame;count=sum(tuple(p[(y*w+x)*3:(y*w+x)*3+3])==(47,158,68)for y in range(105,160)for x in range(674,700));return count>=20 and popup(frame,s,'server',connected_open)and receipt.feed(s,3)
                wait('native-connected',green);result['native_feed_connected']=True;connected_dismiss=anchor('connected-server-dismiss')
                if file_geometry is None:tap('esc')
                else:
                    tap('esc',view=2)
                    files.focus_library({'out':out,'result':result,'stages':stages,'geometry':file_geometry,'shell':shell,'receipt':receipt,'rows':ppm.row_centers,'observation':observation,'last_completed':last_completed,'anchor':anchor,'click':click,'wait':wait,'text':text,'display_ready':lambda f,s:platform.display_ready(*f[:2],s)},connected_dismiss,library_baseline)
                frame=wait('library-before-text',lambda f,s:popup(f,s,None,connected_dismiss)and loaded(f,s,3)and icon_row(f,'text')and(file_geometry is None or file_geometry.normal(f,s,3,shell,receipt,library_baseline,6,ppm.row_centers)));click(200,icon_row(frame,'text'))
                original=wait('native-text',lambda f,s:native.ready_for_view(s,4)and receipt.response(s,'GET','/api/files/text?path=arm-notes.txt')and loaded(f,s,4)and native.text_content_rendered(*f),45);original=capture('text-original.ppm');click(180,184);time.sleep(.2);chord('ctrl','a',view=4)
                for char in 'native saved 71':tap('spc'if char==' 'else char,view=4)
                after=len(text());chord('ctrl','s',view=4);saved=wait('native-saved',lambda f,s:receipt.response(s,'POST','/api/files/edit',after=after)and loaded(f,s,4)and crop(f)!=crop(original));result['native_save_receipt']=True;result['save_receipt']=receipt.response(text(),'POST','/api/files/edit',after=after)
                click(400,141);time.sleep(.3);saved=capture('saved-before-close.ppm');close(4);after=len(text());chord('ctrl','shift','t')
                def reopened(frame,s):
                    identity=native.reopen_identity(s,4)
                    return identity and native.ready_for_view(s,identity[1])and receipt.response(s,'GET','/api/files/text?path=arm-notes.txt',after=after)and loaded(frame,s,identity[1])and crop(frame)!=crop(original)and crop(frame)==crop(saved)
                wait('native-reopened',reopened,35);identity=native.reopen_identity(text(),4);result['native_reopen']=True;result['reopen_identity']=identity;close(identity[1])
                file_driver=None;library_view=3
                if workflow['workflow']=='files':
                    context={'out':out,'inputs':inputs,'result':result,'stages':stages,'geometry':file_geometry,'text':text,'capture':capture,'parse':ppm.parse_ppm,'loaded':loaded,'wait':wait,'anchor':anchor,'click':click,'point':point,'press':press,'tap':tap,'chord':chord,'crop':crop,'rows':ppm.row_centers,'focused_bounds':ppm.focused_bounds,'body_bounds':ppm.body_bounds,'observation':observation,'last_completed':last_completed,'deadline':run_deadline,'native':native,'receipt':receipt,'shell':shell,'alive':lambda:process.poll()is None and(run_deadline is None or time.monotonic()<run_deadline)and 'TEST FAIL'not in text()and 'VERIFICATION FAILED'not in text()}
                    file_driver=files.Driver(context);library_view=file_driver.run(identity[1],crop(saved))
                frame=wait('library-before-image',lambda f,s:loaded(f,s,library_view)and icon_row(f,'image'));point=image_point(frame,file_driver,library_view,icon_row);image_after=anchor('image-open');click(*point)
                image_view=identity[1]+1 if file_driver is None else None
                def image_ready(frame,s):
                    nonlocal image_view
                    if file_driver is not None:image_view=files.launch(s,image_after)
                    if image_view is None:return False
                    if not native.ready_for_view(s,image_view)or not loaded(frame,s,image_view):return False
                    region=native.body_region_bounds(next(r for v,_,_,_,r in reversed(shell.proofs(s))if v==image_view));return receipt.response(s,'GET','/api/media/arm-colors.png')and image.quadrants(*frame,region)
                wait('native-image',image_ready,35);result['native_image']=True
                if file_driver is None:close(image_view)
                else:
                    file_driver.foreground=image_view;file_driver.review('native-files-image',{'path':'arm-colors.png','quadrants':True});file_driver.close(image_view,library_view);file_driver.retire_all()
                if not receipt.no_external_api((out/'fixture.log').read_text(errors='replace')):raise ValueError('outside app API/asset request cannot qualify native hosting')
                result['outside_app_api_requests']=0;call('quit');assert process.wait(timeout=10)==0;result['qemu_exit']=0
    except Exception as error:result['error']=repr(error);raise
    finally:
        result['cleanup']=files.cleanup_owned([('qemu',process),('fixture',server)])
        result.update(elapsed_seconds=time.monotonic()-start,stages=stages);(out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
if __name__=='__main__':main()
