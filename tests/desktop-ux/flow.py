#!/usr/bin/env python3
"""One ordinary desktop workload; all runtime execution belongs on remote runners.

Attach to an explicitly owned session, never discover or reuse a user's VM.
Existing verbose native proofs/ACKs are optional extra evidence. A normal run
qualifies real pixels, completed HTTP operations and owned host file bytes.
"""
import argparse
import ast
import contextlib
import hashlib
import http.client
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import socket
import ssl
import struct
import sys
import time
from urllib.parse import quote, urlsplit
sys.dont_write_bytecode=True
HERE=Path(__file__).resolve().parent
ROOT=HERE.parents[1]
sys.path.insert(0,str(HERE))
import oracle
import clipboard_completion
import listing_ready
import strict_stop
import audio_prefix
import trace_reader
import guest_timing
import window_progress
import menus
import css_syntax
import font_selection
import http_cache

def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
image=load('desktop_ux_image',ROOT/'tests/desktop-media/image_oracle.py')
media=load('desktop_ux_media',ROOT/'tests/desktop-media/prepare_media.py')
audio=load('desktop_ux_audio',ROOT/'tests/desktop-media/audio_oracle.py')

def validate_shared_runtime(serial,views,requests=""):
    """Repeated application opens reuse one host and release each child document."""
    if re.search(r'GET /desktop-surface\.html(?:[ ?])',requests):
        raise ValueError('application surface bootstrap fetched over HTTP')
    hosts=re.findall(r'derp-runtime ready host=(\d+) surfaces=\d+',serial)
    mounts=re.findall(r'derp-runtime mounted host=(\d+) view=(\d+)',serial)
    if len(hosts)!=1:raise ValueError('expected one shared application runtime')
    for view in views:
        if mounts.count((hosts[0],str(view)))!=1:
            raise ValueError(f'surface {view} did not mount once in the shared runtime')
        if not re.search(rf'Shell retirement collected view={view}\b',serial):
            raise ValueError(f'surface {view} retained its document after close')
    return {'host':int(hosts[0]),'released_views':sorted(set(views))}


def prepare_backend(backend,frontend,output,port):
    """Copy normal immutable code/assets and provision a fresh owned library.

    Does not start a server. Runner owns its binary ISA, child PID and cleanup.
    Existing frontend bytes are preserved exactly; one standalone ordinary HTML
    document is added for the independent browser-content scenario.
    """
    output=Path(output).resolve();backend=Path(backend).resolve();frontend=Path(frontend).resolve()
    if not any(output.is_relative_to(ROOT/d) for d in ('target','artifacts')):raise ValueError('ignored output required')
    if not 1<=port<=65535 or port==3001:raise ValueError('dedicated test port required')
    if backend.is_symlink() or not backend.is_file() or frontend.is_symlink():raise ValueError('regular native backend/frontend required')
    files=sorted(p for p in frontend.rglob('*') if p.is_file())
    if any(p.is_symlink() for p in frontend.rglob('*')):raise ValueError('frontend contains symlink')
    output.mkdir(parents=True,exist_ok=False)
    shutil.copyfile(backend,output/'backend');(output/'backend').chmod(0o500)
    shutil.copytree(frontend,output/'dist/client')
    browser=output/'dist/client/assets/desktop-ux.html';browser.parent.mkdir(exist_ok=True)
    if browser.exists() and browser.read_bytes() != (HERE/'fixtures/browser.html').read_bytes():
        raise ValueError('standalone document collision')
    if not browser.exists():shutil.copyfile(HERE/'fixtures/browser.html',browser)
    library=output/'library';library.mkdir()
    inputs=media.inputs()
    inputs.update({'Source/payload.txt':b'Native clipboard ARM payload\n',
                   'CopyTarget/keep.txt':b'Copy destination\n','MoveTarget/keep.txt':b'Move destination\n'})
    for name,data in inputs.items():
        p=library/name;p.parent.mkdir(parents=True,exist_ok=True);p.write_bytes(data)
    config={'port':port,'mediaDirs':[{'path':str(library),'name':'Media',
            'editableFolders':['Source','CopyTarget','MoveTarget','arm-notes.txt']}],
            'dataPath':str(output/'state')}
    (output/'config.json').write_text(json.dumps(config,indent=2)+'\n')
    record={'backend':{'source':str(backend),'sha256':oracle.file_digest(output/'backend')},
            'frontend':{str(p.relative_to(frontend)):oracle.file_digest(p) for p in files},
            'library':{name:hashlib.sha256(data).hexdigest() for name,data in inputs.items()},
            'standalone_browser':oracle.file_digest(browser),'origin':f'http://127.0.0.1:{port}',
            'command':[str(output/'backend'),'--production','--config-path',str(output/'config.json')],
            'cwd':str(output),'policy':'unmodified normal frontend, standalone ordinary HTML; no diagnostic assets'}
    for p in (output/'dist/client').rglob('*'):
        if p.is_file():p.chmod(0o444)
    (output/'inputs.json').write_text(json.dumps(record,indent=2)+'\n')
    return record


class Session:
    """Generic JSON adapter. Only the exact provided owned socket/PID is used."""
    def __init__(self,configuration):
        self.configuration=configuration;self.base=Path(configuration['run']).resolve()
        http_log=Path(configuration.get('http_log',configuration.get('requests')))
        if http_log.is_symlink() or not http_log.is_file():raise FileNotFoundError(f'explicit HTTP log is not a regular file: {http_log}')
        if len(os.fsencode(configuration['qmp']))>=108:raise ValueError('QMP path exceeds Linux AF_UNIX representation')
        self.socket=socket.socket(socket.AF_UNIX);self.socket.settimeout(10)
        self.socket.connect(configuration['qmp']);self.stream=self.socket.makefile('rwb');self.sequence=0
        self._receive();self.call('qmp_capabilities')
    def _receive(self):
        line=self.stream.readline()
        if not line:raise RuntimeError('owned QMP disconnected')
        return json.loads(line)
    def call(self,name,args=None):
        self.sequence+=1;packet={'execute':name,'arguments':args or {},'id':self.sequence}
        self.stream.write(json.dumps(packet).encode()+b'\n');self.stream.flush()
        while True:
            response=self._receive()
            if response.get('id')==self.sequence:
                if 'error' in response:raise RuntimeError(response['error'])
                return response['return']
    def serial(self):
        p=Path(self.configuration['serial']);return p.read_text(errors='replace') if p.exists() else ''
    def requests(self):
        p=Path(self.configuration.get('http_log',self.configuration.get('requests')));return p.read_text(errors='replace') if p.exists() else ''
    def capture(self,name):
        p=self.base/name;self.call('screendump',{'filename':str(p)});return p
    def alive(self):
        try:return self.call('query-status')['running']
        except (OSError,RuntimeError):return False
    def monotonic_ns(self):return time.monotonic_ns()
    def close(self):self.stream.close();self.socket.close()


class Flow:
    def __init__(self,session,library,origin,output):
        self.stop=getattr(session,'stop',strict_stop.StopState())
        self.s=session;self.library=Path(library).resolve();self.origin=origin;self.out=Path(output).resolve()
        if not any(self.out.is_relative_to(ROOT/d) for d in ('target','artifacts')):raise ValueError('ignored output required')
        self.out.mkdir(parents=True,exist_ok=False);self.windows={};self.order=[];self.retired=set();self.uncertain=set();self.foreground=None;self.explorer_view=None;self.results=[];self.capture_cost=[];self.oracle_cost=[];self.last_capture=0;self.frame=None
        self.target=getattr(session,'configuration',{}).get('target','unspecified')
        self.trace=trace_reader.Collector(session,self.out/'trace')
    def now(self):return self.s.monotonic_ns()
    def snapshot(self,label,immediate=False):
        # Generic visual waits sample at most once per second. A correlated
        # guest presentation authorizes one immediate correctness capture.
        delay=1-(time.monotonic()-self.last_capture)
        if delay>0 and not immediate:time.sleep(delay)
        self.trace.collect(force=True);layout_before=self.trace.layouts.current
        started=self.now();path=Path(self.s.capture(str(self.out/f'{label}-{len(self.capture_cost):03}.ppm')))
        frame=oracle.parse_ppm(path.read_bytes());ended=self.now();self.last_capture=time.monotonic()
        self.last_capture_ns=ended;self.last_capture_path=str(path)
        self.capture_cost.append({'path':str(path),'start_ns':started,'end_ns':ended,'duration_ms':(ended-started)/1e6})
        self.trace.collect(force=True);layout_after=self.trace.layouts.current
        stable=layout_before is not None and layout_after is not None and layout_before['id']==layout_after['id']
        frame=oracle.ObservedFrame(frame,layout_after if stable else None)
        self.frame=frame
        return frame,ended
    @strict_stop.terminal
    def event(self,events):
        if getattr(self,'stop',None) is not None:self.stop.input_allowed()
        return self.s.call('input-send-event',{'events':events})
    def point(self,x,y):
        w,h=self.frame[:2]
        self.event([{'type':'abs','data':{'axis':'x','value':round(max(0,min(w-1,x))*32767/(w-1))}},
                    {'type':'abs','data':{'axis':'y','value':round(max(0,min(h-1,y))*32767/(h-1))}}])
    def press(self,key,down):self.event([{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}])
    def key(self,key):self.press(key,True);self.press(key,False)
    def chord(self,*keys):
        for key in keys:
            self.press(key,True)
            if key in ('ctrl','shift','alt'):time.sleep(.06)
        for key in reversed(keys):self.press(key,False)
    def click(self,x,y):
        self.point(x,y)
        for down in (True,False):self.event([{'type':'btn','data':{'button':'left','down':down}}])
    def drag(self,start,end):
        self.point(*start);self.event([{'type':'btn','data':{'button':'left','down':True}}]);time.sleep(.08)
        self.point(*end);time.sleep(.08);self.event([{'type':'btn','data':{'button':'left','down':False}}])
    def type(self,text):
        mapping={' ':'spc','\n':'ret','.':'dot','/':'slash',':':None,'-':'minus','_':None}
        for char in text:
            if char==':':self.chord('shift','semicolon')
            elif char=='_':self.chord('shift','minus')
            elif char.isupper():self.chord('shift',char.lower())
            else:self.key(mapping.get(char,char))
            time.sleep(.015)
    def get(self,path):
        origin=urlsplit(self.origin);connection=(http.client.HTTPSConnection if origin.scheme=='https' else http.client.HTTPConnection)(origin.hostname,origin.port,timeout=5)
        try:
            connection.request('GET',path);response=connection.getresponse();payload=response.read()
            if response.status!=200:raise ValueError(f'host read {path}: HTTP{response.status}')
            return json.loads(payload)
        finally:connection.close()
    @strict_stop.terminal
    def wait(self,label,predicate,timeout=35,frame_ready=False):
        deadline=time.monotonic()+timeout;last=None;self.last_wait_reason=None;first=True
        while True:
            serial=self.s.serial()
            self.observe_admitted(serial)
            if oracle.CRASH.search(serial) or not self.s.alive():raise RuntimeError('guest crash/stopped')
            frame,ns=self.snapshot(label,immediate=True) if frame_ready and first else self.snapshot(label)
            first=False
            check_started=self.now()
            try:
                result=predicate(frame,serial,self.s.requests())
                if result:return frame,ns,result
                self.last_wait_reason='completion predicate remained false'
            except ValueError as error:last=str(error);self.last_wait_reason=last
            finally:self.oracle_cost.append({'stage':label,'duration_ms':(self.now()-check_started)/1e6})
            if frame_ready:raise RuntimeError(label+': correlated frame failed content oracle'+(f': {last}' if last else ''))
            if time.monotonic()>=deadline:raise TimeoutError(label+(f': {last}' if last else ''))
    def bounds(self,view):
        if view not in self.windows:raise ValueError('unknown stable view')
        bounds=self.windows[view].get('bounds')
        if bounds is None:raise ValueError(f'admitted view={view} has unknown geometry; action blocked')
        return bounds
    def observe_admitted(self,serial):
        rows=[(m.start(),{'view':int(m[1]),'app':int(m[2]),'reopen':m[3]=='true'}) for m in oracle.LAUNCH.finditer(serial)]
        rows += [(m.start(),{'view':int(m[2]),'app':int(m[1]),'role':'browser'}) for m in re.finditer(r'shell-created id=(\d+) view=(\d+)',serial)]
        for _,row in sorted(rows,key=lambda item:item[0]):
            view=row['view']
            if view not in self.windows and view not in self.retired:
                self.windows[view]=dict(row,bounds=None,geometry='unobserved',admitted=True)
                if view not in self.order:self.order.append(view)
    def body(self,view):return oracle.body_bounds(self.bounds(view))
    def identify(self,serial,frame,after=0):
        rows=oracle.launches(serial[after:])
        if not rows:raise ValueError('no fresh native launch identity')
        row=rows[-1];row.update(bounds=oracle.focused_bounds(frame),geometry='measured',admitted=True);self.windows[row['view']]=row
        self.foreground=row['view']
        if row['view'] not in self.order:self.order.append(row['view'])
        return row['view']
    def focus(self,view):
        bounds=self.bounds(view)
        matches=lambda frame:all(abs(a-b)<=2 for a,b in zip(oracle.focused_bounds(frame),bounds))
        if self.foreground==view and matches(self.frame):return
        if view in self.uncertain:raise ValueError('window order uncertain after failed stage; focus blocked')
        index=self.order.index(view)
        higher=[self.bounds(other) for other in self.order[index+1:] if other in self.windows]
        point=oracle.focus_point(bounds,higher,browser=self.windows[view].get('role')=='browser')
        self.click(*point);self.wait('focus-known-window',lambda f,s,r:matches(f))
        self.foreground=view;self.order.remove(view);self.order.append(view)
    def painted(self,frame,serial,view):
        attestation=oracle.attest(frame,serial,view)
        region=oracle.content(frame,self.body(view));data=oracle.region_bytes(frame,region)
        return len(set(data[i:i+3] for i in range(0,len(data),3)))>12 and attestation
    def rows_rendered(self,frame,body):
        width,height,pixels=frame;x,y,w,h=body
        count=0
        for py in range(y+120,min(height,y+h-20)):
            for px in range(x+18,min(width,x+46)):
                r,g,b=pixels[(py*width+px)*3:(py*width+px)*3+3]
                count+=r<100 and g>65 and b>100 and b>r+30
        return count>=16
    @strict_stop.terminal
    def action(self,name,view,send,complete,*,timeout=35,new_window=False,affected='content',semantic_kind=None,semantic_layout=None):
        trace_before=self.trace.collect(force=True) if hasattr(self,'trace') else None
        before=self.frame;serial_offset=len(self.s.serial());request_offset=len(self.s.requests());sent=self.now();ack=None
        identity=f'{name}-{sent}'
        record={'action_id':identity,'name':name,'view':view,'expected_view':view,'sent_ns':sent,
                'qmp_accepted':False,'qmp_accepted_ns':None,'ack_ns':None,'capture_ns':None,
                'serial_offset':serial_offset,'request_offset':request_offset,'phase':'sent','trace_sequence_before':trace_before,'semantic_kind':semantic_kind,'semantic_layout':semantic_layout}
        self.write_action(record)
        def done(frame,serial,requests):
            nonlocal ack
            fresh=serial[serial_offset:]
            if view is not None and ack is None and re.search(rf'Shell input completed view={view} token=\d+ status=0(?=\s|$)',fresh):ack=self.now()
            return complete(frame,serial,requests[request_offset:])
        self.action_serial_offset=serial_offset
        try:
            send();record.update(qmp_accepted=True,qmp_accepted_ns=self.now())
            completion=None;visual_timeout=timeout
            if semantic_kind is not None and trace_before is not None:
                deadline=time.monotonic()+timeout
                while completion is None:
                    serial=self.s.serial()
                    if oracle.CRASH.search(serial) or not self.s.alive():raise RuntimeError('guest crash/stopped')
                    self.trace.collect(force=True)
                    completion=guest_timing.presented_after(self.trace.events,trace_before,view,semantic_kind)
                    if completion is not None:break
                    if time.monotonic()>=deadline:raise TimeoutError(name+': no correlated content presentation')
                    time.sleep(.1)
                visual_timeout=max(.01,deadline-time.monotonic())
            frame,captured,evidence=self.wait(name,done,visual_timeout,frame_ready=True) if completion else self.wait(name,done,timeout)
            if view is None:view=self.identify(self.s.serial(),frame,serial_offset)
            if completion and completion[1]['view']!=view:raise ValueError('presented view differs from visual oracle')
            region=oracle.content(frame,self.body(view)) if affected=='content' else oracle.text_region(self.body(view)) if affected=='text' else (*self.bounds(view)[:2],self.bounds(view)[2],36)
            change=oracle.changed_pixels(before,frame,region) if before and before[:2]==frame[:2] else 0
            attestation=oracle.attest(frame,self.s.serial(),view)
            record.update(view=view,expected_view=view,ack_ns=ack,capture_ns=captured,changed_pixels=change,
                          semantic_pixels=True,operation_evidence=bool(evidence),new_window=new_window,affected=affected,
                          latest_proof_valid=True if attestation['available'] else None,evidence=evidence,
                          capture_path=getattr(self,'last_capture_path',None))
            record.update(oracle.qualify(record));record.update(phase='finished',status='passed')
            record['trace_sequence_after']=self.trace.collect(force=True) if hasattr(self,'trace') else None
            self.write_action(record);return record
        except Exception as error:
            if hasattr(self.s, 'diagnostic_state'): self.s.diagnostic_state(name)
            try:
                record['trace_sequence_after']=self.trace.collect(force=True) if hasattr(self,'trace') else None
            except Exception as trace_error:
                record['trace_error']=str(trace_error)
            strict_stop.fail(self,error,'action:'+name)
            captured=getattr(self,'last_capture_ns',None)
            record.update(phase='finished',status='blocked',ack_ns=ack,capture_ns=captured if captured and captured>=sent else None,
                          error=f'{type(error).__name__}: {error}',last_reason=getattr(self,'last_wait_reason',None),
                          capture_path=getattr(self,'last_capture_path',None));self.write_action(record);raise
    def write_action(self,record):
        with (self.out/'actions.jsonl').open('a') as log:log.write(json.dumps(record)+'\n')
    def stage(self,name,function):
        started=self.now()
        if strict_stop.stopped(self):
            self.results.append({'stage':name,'status':'blocked','category':'strict-stop',
                                 'started_ns':None,'finished_ns':started,'invoked':False})
            self.save();return
        try:
            value=function();partial=name=='cleanup' and any(not row.get('closed',False) for row in value)
            if partial:strict_stop.fail(self,RuntimeError('native cleanup incomplete'),name)
            self.results.append({'stage':name,'status':'blocked' if partial else 'passed',
                                 'category':'partial-cleanup' if partial else None,'started_ns':started,'finished_ns':self.now(),'result':value})
        except BaseException as error:
            if not isinstance(error,Exception) and not getattr(getattr(self,'stop',None),'enabled',False):raise
            strict_stop.fail(self,error,'stage:'+name)
            try:serial=self.s.serial();crash=bool(oracle.CRASH.search(serial)) or not self.s.alive()
            except BaseException:
                if not strict_stop.stopped(self):raise
                crash=False
            category='guest-crash' if crash else 'blocked' if isinstance(error,(KeyError,ValueError,AttributeError,TypeError)) else 'unresolved-outcome'
            self.results.append({'stage':name,'status':'failed' if crash else 'blocked','category':category,'started_ns':started,'finished_ns':self.now(),'error':f'{type(error).__name__}: {error}'})
            self.foreground=None
            self.uncertain.update(self.windows)
        self.save()
    def save(self):
        serial=self.s.serial();result={'target':self.target,'stages':self.results,'windows':self.windows,'window_order':self.order,'sampling':self.capture_cost,'oracle_checks':self.oracle_cost,
            'sampling_totals_ms':{'capture_and_parse':sum(row['duration_ms'] for row in self.capture_cost),'qualification':sum(row['duration_ms'] for row in self.oracle_cost)},
            'instrumentation':'existing-verbose' if 'shell-body view=' in serial else 'normal',
            'timing_policy':'guest revision-to-scanout timings in userflow-summary.json; screenshots are correctness checks and host upper bounds; generic visual waits use >=1s spacing'}
        if getattr(self,'stop',None) is not None and self.stop.enabled:result['strict_stop']=self.stop.receipt()
        (self.out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
    @staticmethod
    def desktop_ready(frame,serial):
        if 'shell-start status=0' not in serial:return False
        layout=getattr(frame,'presented_layout',None)
        return bool(layout and 3 in layout['controls'])
    def initial(self):
        self.wait('desktop-ready',lambda f,s,r:self.desktop_ready(f,s),90)
        automatic=bool(oracle.launches(self.s.serial()))
        if not automatic:
            self.open_launcher()
            self.click(180,310)
        def ready(frame,serial,requests):
            rows=oracle.launches(serial)
            if not rows or '/api/files?' not in requests:return False
            self.identify(serial,frame);view=rows[-1]['view']
            return f'derp-native ready view={view}' in serial and self.rows_rendered(frame,self.body(view)) and self.painted(frame,serial,view)
        frame,_,_=self.wait('initial-library',ready,90)
        self.root=self.foreground;self.explorer_view=self.root;self.windows[self.root]['directory']='';self.windows[self.root]['role']='explorer'
        self.listing=self.get('/api/files?virtual_browser=true&dir=&offset=0')['files']
        return {'view':self.root,'automatic':automatic,'bounds':self.bounds(self.root),'row_paths':[r['path'] for r in self.listing],'body_sha256':hashlib.sha256(oracle.region_bytes(frame,self.body(self.root))).hexdigest()}
    def admit_primary(self):
        # The admitted guest source adopts its initial Browser/ViewId(1) before
        # managed creation. Bind that identity to the actual boot focus/resize,
        # current measured chrome and owned body, never a taskbar position.
        def ready(frame,serial,requests):
            if 'shell-start status=0' not in serial:return False
            if oracle.launches(serial) or re.search(r'shell-created id=\d+ view=\d+',serial):
                raise RuntimeError('primary admission must precede managed launch')
            resize=re.search(r'input-dispatch command=ViewResize \{ window: WindowId\(NodeId\((\d+)\)\), width: (\d+), height: (\d+) \} result=Ok\(Completed\)',serial)
            if not resize:return False
            node,width,height=map(int,resize.groups());bounds=oracle.focused_bounds(frame)
            if oracle.body_bounds(bounds)[2:]!=(width,height):return False
            if not self._primary_owned(frame,serial,node,bounds):return False
            return {'app':1,'view':1,'native_window':node,'bounds':bounds,'role':'browser','geometry':'measured'}
        _,_,identity=self.wait('initial-primary-browser',ready,90)
        self.windows[1]=identity;self.order.insert(0,1);self.foreground=1
        return identity
    @staticmethod
    def _primary_owned(frame,serial,node,bounds,require_focus=True):
        if oracle.focused_bounds(frame)!=bounds:return False
        focus=re.findall(r'input-dispatch command=ViewFocus \{ window: (None|Some\(WindowId\(NodeId\(\d+\)\)\)), active: (true|false) \} result=Ok\(Completed\)',serial)
        allowed={(f'Some(WindowId(NodeId({node})))','true')}
        if not require_focus:allowed.add(('None','true'))  # Address entry stays in UI2.
        if not focus or focus[-1] not in allowed:return False
        # Ownership remains valid for a uniformly blank initial document.
        # Navigation/button completion separately require normal paint proofs
        # and the fixture's semantic pixels, not this identity check alone.
        matches=[m for m in oracle.PROOF.finditer(serial) if m[1]=='body' and m[2]=='1']
        if not matches:return False
        m=matches[-1];source,output,count=int(m[3],16),int(m[4],16),int(m[5])
        proof={'regions':ast.literal_eval(m[7])}
        if source!=output or count<64 or oracle.fingerprint(frame,proof['regions'])!=(source,count):return False
        x,y,w,h=oracle.body_bounds(bounds)
        if not proof['regions'] or any(rx<x or ry<y or rw<=0 or rh<=0 or rx+rw>x+w or ry+rh>y+h for rx,ry,rw,rh in proof['regions']):return False
        regions=proof['regions']
        if sum(rw*rh for _,_,rw,rh in regions)<w*h-12*12:return False
        if any(max(a[0],b[0])<min(a[0]+a[2],b[0]+b[2]) and max(a[1],b[1])<min(a[1]+a[3],b[1]+b[3]) for i,a in enumerate(regions) for b in regions[i+1:]):return False
        overlay=oracle.latest_proof(serial,2,'overlay')
        return bool(overlay and oracle.fingerprint(frame,overlay['regions'])==(overlay['source'],overlay['count']))
    @staticmethod
    def _browser_retired(serial,view,after):
        fresh=serial[after:];positions=[]
        for pattern in (rf'^Shell retirement cancel view={view} requests=(\d+) controllers=(\d+)\r?$',
                        rf'^Shell retirement collected view={view}\r?$',
                        rf'^Shell retirement barrier view={view}\r?$',
                        rf'^AluminOS: browser-native shell-closed view={view} proof=1\r?$'):
            matches=list(re.finditer(pattern,fresh,re.M))
            if not matches:return False
            positions.append(matches[-1].start())
        # A rejected barrier may legitimately produce another collected probe.
        if positions!=sorted(set(positions)):return False
        return {'view':view,'serial_offsets':[after+p for p in positions]}
    def launcher(self):
        self.open_launcher()
        record=self.action('second-library',None,lambda:self.click_control(2),
            lambda f,s,r:bool(oracle.launches(s[self.action_serial_offset:])) and self.rows_rendered(f,oracle.body_bounds(oracle.focused_bounds(f))),new_window=True,semantic_kind=1)
        self.explorer_view=record['view'];self.windows[self.explorer_view].update(role='explorer',directory='')
        return record
    def click_control(self,target):
        x,y,w,h=oracle.control_bounds(self.frame,target)
        self.click(x+w//2,y+h//2)
    def open_launcher(self):
        if not oracle.launcher_open(self.frame):self.click_control(3)
        self.wait('launcher',lambda f,s,r:oracle.launcher_open(f) and oracle.launcher_address(f))
    def fresh_explorer(self):
        self.launcher()
        if self.explorer_view is None or self.foreground!=self.explorer_view:raise ValueError('no authenticated foreground explorer')
        self.listing=self.get('/api/files?virtual_browser=true&dir=&offset=0')['files']
        return self.explorer_view
    def row(self,view,path):
        matches=[i for i,row in enumerate(self.listing) if row['path']==path]
        if len(matches)!=1:raise ValueError('fixture row missing/ambiguous: '+path)
        x,y,w,h=self.body(view);centers=oracle.row_centers(self.frame,self.body(view));index=matches[0]
        if len(centers)!=len(self.listing):raise ValueError('driver unsupported: ambiguous or offscreen normal table; use keyboard scrolling')
        return x+min(160,w//2),centers[index]
    def activate_row(self,view,path,select=False):
        self.focus(view)
        try:
            point=self.row(view,path)
        except ValueError as error:
            if getattr(getattr(self,'stop',None),'enabled',False):
                strict_stop.fail(self,error,'activate-row');raise
            # The current normal directory binding implements Home/ArrowDown
            # with scrollIntoView. Start from a measured row without opening it.
            centers=oracle.row_centers(self.frame,self.body(view));x,y,w,h=self.body(view)
            self.press('ctrl',True);time.sleep(.12);self.click(x+150,centers[0]);time.sleep(.12);self.press('ctrl',False)
            self.key('home')
            index=next(i for i,row in enumerate(self.listing) if row['path']==path)
            for _ in range(index):self.key('down');time.sleep(.04)
            self.snapshot('keyboard-scroll-target')
            if not select:self.key('ret')
            return
        if select:
            self.press('ctrl',True);time.sleep(.12);self.click(*point);time.sleep(.12);self.press('ctrl',False)
        else:self.click(*point)
    def browse(self):
        view=self.explorer_view;self.focus(view);self.active=view
        record=self.action('browse-source',view,lambda:self.activate_row(view,'Source'),
            lambda f,s,r:'/api/files?virtual_browser=true&dir=Source&offset=0 status=200' in r and self.painted(f,s,view))
        self.windows[view]['directory']='Source'
        return record
    def userflow(self):
        """Repeated ordinary launch -> directory round trips -> PNG open/close."""
        if self.trace.collect(force=True) is None:raise ValueError('userflow requires guest observation support')
        records=[]
        for iteration in range(3):
            launched=self.launcher();launched['iteration']=iteration;records.append(launched)
            view=self.explorer_view
            for directory in ('Source','CopyTarget'):
                for target,send in ((directory,lambda d=directory:self.activate_row(view,d)),
                                    ('',lambda:self.click(self.body(view)[0]+148,self.body(view)[1]+18))):
                    path='/api/files?virtual_browser=true&dir='+quote(target,safe='')+'&offset=0'
                    expected=self.get(path)['files']
                    response=listing_ready.ResponseSeen(path,0)
                    def ready(frame,serial,requests):
                        response.observe(requests,self.now)
                        centers=oracle.row_centers(frame,self.body(view))
                        # row_centers measures colored file icons, excluding the gray parent arrow.
                        if len(centers)!=len(expected):return False
                        return self.painted(frame,serial,view) and {'directory':target,'rows':len(centers),'response':response.receipt()}
                    record=self.action('directory-'+(target or 'root'),view,send,ready,semantic_kind=1)
                    self.windows[view]['directory']=target;self.listing=expected
                    record['iteration']=iteration;records.append(record)
            before=len(self.s.serial())
            def opened(frame,serial,requests):
                if not oracle.launches(serial[before:]):return False
                new=self.identify(serial,frame,before)
                return image.quadrants(*frame,self.body(new)) and self.painted(frame,serial,new)
            record=self.action('image-open',None,lambda:self.activate_row(view,'arm-colors.png'),opened,new_window=True,timeout=45,semantic_kind=2)
            record['iteration']=iteration;records.append(record)
            self.close(record['view']);self.close(view)
        proof=validate_shared_runtime(self.s.serial(),[r['view'] for r in records if r['name'] in ('second-library','image-open')],self.s.requests())
        (self.out/'shared-runtime.json').write_text(json.dumps(proof,indent=2)+'\n')
        return records

    def output_modes(self):
        import struct
        peer=getattr(self.s,'display_peer',None)
        if peer is None:raise ValueError('owned display peer required')
        results=[]
        for width,height in ((800,600),(1280,720),(1920,1080)):
            peer.sendall(struct.pack('>BBHHBBIHHHHI',251,0,width,height,1,0,0,0,0,width,height,0))
            def ready(frame,serial,requests):
                if frame[:2]!=(width,height):return False
                layout=getattr(frame,'presented_layout',None)
                if layout is None:return False
                for view,window in self.windows.items():
                    bounds=layout['windows'].get(view)
                    if bounds is None:return False
                    x,y,w,h=bounds
                    if x<0 or y<40 or x+w>width or y+h>height:return False
                    window['bounds']=bounds
                return all(self.painted(frame,serial,view) for view in self.windows)
            self.wait('output-'+str(width)+'x'+str(height),ready)
            results.append({'width':width,'height':height,'windows':len(self.windows)})
        return results

    def geometry(self):
        view=self.explorer_view;self.focus(view);x,y,w,h=self.bounds(view)
        dx=80 if x+w+80<self.frame[0] else -20;dy=55 if y+h+55<self.frame[1] else -10
        expected=(x+dx,y+dy,w,h)
        def geometry_done(frame,serial,requests):
            actual=oracle.focused_bounds(frame)
            if not oracle.geometry_matches(actual,expected):return False
            self.windows[view]['bounds']=actual
            return self.painted(frame,serial,view)
        record=self.action('title-drag',view,lambda:self.drag((x+20,y+18),(x+20+dx,y+18+dy)),geometry_done,semantic_layout={'view':view,'bounds':expected,'focused':view})
        x,y,w,h=self.bounds(view)
        target=(min(self.frame[0]-2,x+w+50),min(self.frame[1]-2,y+h+35))
        expected=(x,y,w+target[0]-(x+w-6),h+target[1]-(y+h-6))
        record2=self.action('corner-resize',view,lambda:self.drag((x+w-6,y+h-6),target),
            geometry_done,semantic_layout={'view':view,'bounds':expected,'focused':view})
        root=self.root;rx,ry,rw,rh=self.bounds(root)
        focus=self.action('focus-original-library',root,lambda:self.focus(root),
            lambda f,s,r:all(abs(a-b)<=2 for a,b in zip(oracle.focused_bounds(f),self.bounds(root))) and self.painted(f,s,root),affected='title',semantic_layout={'view':root,'bounds':self.bounds(root),'focused':root})
        x,y,w,h=self.bounds(view)
        refocus=self.action('focus-moved-library',view,lambda:self.focus(view),
            lambda f,s,r:all(abs(a-b)<=2 for a,b in zip(oracle.focused_bounds(f),self.bounds(view))) and self.painted(f,s,view),affected='title',semantic_layout={'view':view,'bounds':self.bounds(view),'focused':view})
        return [record,record2,focus,refocus]
    def open_file(self,path,name,predicate,timeout=45,affected='content',required_request=None):
        view=self.fresh_explorer();before=len(self.s.serial())
        def done(frame,serial,requests):
            if not oracle.launches(serial[before:]):return False
            new=self.identify(serial,frame,before)
            requested=required_request in requests if required_request else path in self.s.requests()
            return requested and predicate(frame,serial,new)
        return self.action(name,None,lambda:self.activate_row(view,path),done,timeout=timeout,new_window=True,affected=affected)
    def png(self):
        opened=self.open_file('arm-colors.png','png-open',lambda f,s,v:image.quadrants(*f,self.body(v)) and self.painted(f,s,v))
        view=opened['view']
        rotated=self.action('png-rotate',view,lambda:self.key('r'),lambda f,s,r:image.quadrants(*f,self.body(view),90))
        def original(f,s,r):
            result=image.quadrants(*f,self.body(view),0)
            return result and abs(result['bounds'][2]-result['bounds'][0]-320)<=2 and abs(result['bounds'][3]-result['bounds'][1]-180)<=2
        restored=self.action('png-original',view,lambda:(self.key('0'),self.key('1')),original)
        self.close(view)
        reopened=self.open_file('arm-colors.png','png-reopen',lambda f,s,v:image.quadrants(*f,self.body(v)) and self.painted(f,s,v))
        reopened['mechanism']='ordinary filename open after confirmed close; closed-history shortcut not exposed by normal frontend'
        self.close(reopened['view']);return [opened,rotated,restored,reopened]
    def close(self,view):
        self.focus(view)
        browser=self.windows[view].get('role')=='browser'
        offset=len(self.s.serial())
        x,y,w,h=self.bounds(view);self.click(x+w-20,y+18)
        _,_,proof=self.wait('close',lambda f,s,r:self._browser_retired(s,view,offset) if browser else f'derp-native closed view={view} result=Ok(())' in s[offset:])
        self.windows.pop(view,None)
        self.retired.add(view)
        self.uncertain.discard(view)
        if view in self.order:self.order.remove(view)
        self.foreground=self.order[-1] if self.order and self.order[-1] not in self.uncertain else None
        return proof
    @staticmethod
    def _browser_panel(frame,body,color):
        x,y,w,h=body;width=frame[0];pixels=frame[2]
        points=[(px,py) for py in range(y,y+h) for px in range(x,x+w) if pixels[(py*width+px)*3:(py*width+px)*3+3]==color]
        if len(points)!=300*90:raise ValueError('ordinary browser result panel missing or occluded')
        left=min(p[0] for p in points);top=min(p[1] for p in points)
        if max(p[0] for p in points)!=left+299 or max(p[1] for p in points)!=top+89:raise ValueError('ambiguous ordinary browser result panel')
        return left,top,300,90
    def primary_input(self):
        primary=self.windows.get(1)
        if not primary or primary.get('role')!='browser' or 'native_window' not in primary:raise ValueError('ordinary primary was not admitted at startup')
        node=primary['native_window'];bounds=self.bounds(1);self.focus(1)
        self.wait('primary-focus',lambda f,s,r:self._primary_owned(f,s,node,bounds))
        offset=len(self.s.serial());self.chord('ctrl','l')
        def address_ready(frame,serial,requests):
            fresh=serial[offset:]
            editors=re.findall(r'editor-snapshot view=2 editor=(\d+) generation=(\d+) focused=(\d+) selection=(\d+)\.\.(\d+) composing=(\d+)',fresh)
            if not editors:return False
            editor,generation,focused,start,end,composing=map(int,editors[-1])
            return editor>0 and generation>0 and focused==1 and start==0 and end>0 and composing==0 and bool(re.search(r'input-dispatch command=ViewKey \{ window: None, key: Us\(\x27l\x27\), state: Released, modifiers: \d+ \} result=Ok\(Completed\)',fresh))
        self.wait('primary-address-focus',address_ready)
        def loaded(frame,serial,requests):
            return 'Shell browser navigate view=1 status=0' in serial[self.action_serial_offset:] and 'GET /assets/desktop-ux.html status=200' in requests and self._primary_owned(frame,serial,node,bounds,False) and oracle.attest(frame,serial,1)['available'] and oracle.browser_content(frame,self.body(1))
        navigation=self.action('primary-https-navigation',1,lambda:(self.chord('ctrl','a'),self.type('https://aluminos.test/assets/desktop-ux.html'),self.key('ret')),loaded)
        panel=self._browser_panel(self.frame,self.body(1),b'\xb4\x32\x46');left,top,_,_=panel
        # The unchanged fixture places its button immediately before this
        # rendered panel, separated by20px; this point is20px above its bottom.
        if left+60>=bounds[0]+bounds[2] or top-40<bounds[1]+36:raise ValueError('ordinary browser button outside primary body')
        def changed(frame,serial,requests):
            fresh=serial[self.action_serial_offset:]
            released=rf'input-dispatch command=ViewPointer \{{ window: Some\(WindowId\(NodeId\({node}\)\)\), kind: 1,.*? \}} result=Ok\(Completed\)'
            return bool(re.search(released,fresh)) and self._primary_owned(frame,serial,node,bounds) and oracle.attest(frame,serial,1)['available'] and self._browser_panel(frame,self.body(1),b'\x1e\xa0\x50')==panel
        clicked=self.action('primary-button-input',1,lambda:self.click(left+60,top-40),changed)
        return {'view':1,'native_window':node,'navigation':navigation,'button':clicked}
    def text(self):
        opened=self.open_file('arm-notes.txt','text-open',lambda f,s,v:oracle.text_content(f,self.body(v),self.target) and oracle.attest(f,s,v),timeout=60,affected='text',required_request='DERP GET /api/files/text?path=arm-notes.txt status=200')
        view=opened['view'];x,y,w,h=self.body(view);file=self.library/'arm-notes.txt';before=file.read_bytes()
        before_edit_frame=self.frame
        expected=before+b'ux saved\n'
        request_offset=len(self.s.requests())
        try:
            self.click(x+120,y+90);self.chord('ctrl','end');self.type('ux saved\n');self.chord('ctrl','s')
            frame,ns,_=self.wait('text-save',lambda f,s,r:file.read_bytes()==expected and 'POST /api/files/edit status=200' in r[request_offset:] and oracle.text_content(f,self.body(view),self.target) and oracle.changed_pixels(before_edit_frame,f,oracle.editor_text_region(self.body(view)))>=128 and oracle.attest(f,s,view),15)
            return {'opened':opened,'edit':'saved','sha256':oracle.file_digest(file),'exact_bytes':file.read_text()}
        except BaseException as error:
            strict_stop.fail(self,error,'text');raise
        finally:
            if not strict_stop.stopped(self):self.close(view)
    def audio_evidence(self,phase):
        sequence=getattr(self,'audio_snapshot_sequence',0);self.audio_snapshot_sequence=sequence+1
        return self.out/'audio-prefix-observations'/f'{sequence:04d}-{phase}'
    def audio_snapshot(self,path,phase):
        return audio_prefix.observe(path,self.audio_evidence(phase),oracle.wave_prefix)
    def audio(self):
        run_dir=Path(getattr(self.s,'run',getattr(self.s,'base',self.out.parent)))
        waveform=run_dir/'audio.wav'
        try:
            baseline=audio_prefix.baseline(waveform,self.audio_evidence('baseline'),oracle.wave_prefix)
            audio_prefix.record(self.out/'audio-baseline.json',baseline.summary())
            contract=audio_prefix.LivePCMContract(baseline)
        except BaseException as error:
            strict_stop.fail(self,error,'audio-baseline');raise
        serial_offset=len(self.s.serial())
        native_baseline=audio.last_native_cycle(self.s.serial()[:serial_offset])
        qualified={}
        def played(frame,serial,view):
            observation=self.audio_snapshot(waveform,'playback')
            if observation is None:return False
            data,info=observation
            progress=contract.progress(data,info)
            if not progress.payload or not any(progress.payload) or progress.frames<info['rate']*3.9:return False
            # QEMU updates RIFF lengths on close. Preserve actual prefix bytes
            # and finalize only this owned copy, then run the unchanged full
            # four-second440Hz/opposite-channel waveform qualifier.
            checkpoint=self.out/f'audio-prefix-{len(self.capture_cost):03}.wav';copy=bytearray(data[:info['data_offset']]+progress.payload)
            struct.pack_into('<I',copy,4,len(copy)-8);struct.pack_into('<I',copy,info['data_offset']-4,len(progress.payload));checkpoint.write_bytes(copy)
            qualified.update(format=info,baseline=baseline.summary(),progress=progress.summary(),waveform=audio.check_wave(checkpoint),checkpoint=str(checkpoint))
            worker,ends=audio.native_cycles(serial[serial_offset:],1)
            frames,completed,nonzero=audio.native_cycle_delta(worker,ends[0],native_baseline)
            # Same complete-source window used by the existing native media
            # oracle; normal playback retires192000 (the probe may pad480).
            if not (192000<=frames<=193440 and frames%480==0 and completed==frames and nonzero==383360):
                raise audio_prefix.AudioContractError('native audio did not retire the complete fixed source')
            qualified['native_output']={'worker':worker,'frames':frames,'completed':completed,'nonzero':nonzero}
            return self.painted(frame,serial,view)
        import media_controls
        control={}
        def ready(frame,serial,view):
            if not self.painted(frame,serial,view):return False
            try:control.update(media_controls.playback_button(frame,self.body(view)))
            except ValueError:return False
            return True
        opened=self.open_file('arm-tone.wav','audio-open',ready,timeout=45)
        view=opened['view']
        try:
            self.action('audio-play-output',view,lambda:self.click(*control['point']) if control['state']=='paused' else None,
                lambda frame,serial,requests:played(frame,serial,view),timeout=45)
            return {'opened':opened,'waveform':str(waveform),'bytes':waveform.stat().st_size,
                    'sha256_at_checkpoint':oracle.file_digest(waveform),'qualified':qualified,
                    'claim':'unchanged complete host waveform qualifier; native retirement/listening acceptance separate'}
        except BaseException as error:
            strict_stop.fail(self,error,'audio');raise
        finally:
            if not strict_stop.stopped(self):self.close(view)
    def audio_retirement(self):
        results=[]
        output=self.out
        for cycle in range(8):
            before=set(self.windows)
            self.out=output/f'audio-cycle-{cycle}'
            self.out.mkdir()
            try:
                result=self.audio()
                # Each cycle owns its explorer too. Preserve pre-existing windows.
                for view in sorted(set(self.windows)-before,reverse=True):self.close(view)
                results.append({'cycle':cycle,'audio':result})
            finally:
                self.out=output
                (output/'audio-retirement.json').write_text(json.dumps(results,indent=2)+'\n')
        return results

    def clipboard(self):
        # Operate in an independently opened fresh root explorer; failed text or
        # image stages cannot turn a random foreground control into file input.
        view,listing=self.clipboard_explorer('clipboard-source-ready')
        payload=(self.library/'Source/payload.txt').read_bytes()
        self.clipboard_row(view,'Source',listing,select=True);self.chord('ctrl','c')
        listing=self.clipboard_escape(view,'clipboard-copy-dismissed')
        offset=len(self.s.requests());self.clipboard_row(view,'CopyTarget',listing);after=self.now()
        self.clipboard_listing(view,'copy-directory',after,directory='CopyTarget',request_after=offset)
        copied=self.library/'CopyTarget/Source/payload.txt'
        copied_record=self.clipboard_transfer('clipboard-copy',view,copied,payload,False)
        listing=self.clipboard_escape(view,'clipboard-copy-normal')
        point=self.clipboard_point(view,'CopyTarget/Source',listing,inset=150)
        self.press('ctrl',True);time.sleep(.12);self.click(*point);time.sleep(.12);self.press('ctrl',False)
        self.clipboard_listing(view,'clipboard-cut-ready',self.now())
        self.chord('ctrl','x');self.clipboard_escape(view,'clipboard-cut-dismissed',require_all_rows=False)
        view,listing=self.clipboard_explorer('clipboard-move-root-ready')
        offset=len(self.s.requests());self.clipboard_row(view,'MoveTarget',listing);after=self.now()
        self.clipboard_listing(view,'move-directory',after,directory='MoveTarget',request_after=offset)
        moved=self.library/'MoveTarget/Source/payload.txt'
        moved_record=self.clipboard_transfer('clipboard-move',view,moved,payload,True,removed=copied)
        return {'copy':copied_record,'move':moved_record,'source_preserved':(self.library/'Source/payload.txt').read_bytes()==payload,'moved_sha256':oracle.file_digest(moved)}
    def clipboard_explorer(self,label):
        request_after=len(self.s.requests());view=self.fresh_explorer()
        return view,self.clipboard_listing(view,label,self.now(),directory='',request_after=request_after)
    def clipboard_point(self,view,path,listing,inset=160):
        # This finite fixture has visible rows. Reject unsupported/offscreen
        # geometry; drive the explicit fresh receipt, never cached self.frame.
        indices=[i for i,p in enumerate(listing['row_paths']) if p==path]
        if listing['view']!=view or listing['bounds']!=list(self.bounds(view)) or len(indices)!=1 or len(listing['centers'])!=len(listing['row_paths']):
            raise ValueError('clipboard row identity/geometry missing or offscreen')
        x,y,w,h=oracle.body_bounds(listing['bounds'])
        return x+min(inset,w//2),listing['centers'][indices[0]]
    def clipboard_row(self,view,path,listing,select=False):
        point=self.clipboard_point(view,path,listing)
        if select:
            self.press('ctrl',True);time.sleep(.12);self.click(*point);time.sleep(.12);self.press('ctrl',False)
        else:self.click(*point)
    def clipboard_escape(self,view,label,require_all_rows=True):
        after=len(self.s.serial());self.key('esc')
        return self.clipboard_listing(view,label,self.now(),escape_after=after,require_all_rows=require_all_rows)
    def clipboard_listing(self,view,label,after_ns,directory=None,request_after=None,escape_after=None,require_all_rows=True):
        directory=self.windows[view].get('directory','') if directory is None else directory
        path='/api/files?virtual_browser=true&dir='+quote(directory,safe='')+'&offset=0'
        self.listing=self.get(path)['files']
        response=listing_ready.ResponseSeen(path,request_after) if request_after is not None else None
        def ready(frame,serial,requests):
            capture=self.capture_cost[-1]
            if response is not None:
                first=response.seen_ns is None;observed=response.observe(requests,self.now)
                if first and response.seen_ns is not None:
                    (self.out/f'{label}-response.json').write_text(json.dumps(response.receipt()|{'rejected_capture':capture},indent=2)+'\n')
                if not observed:return False
            boundary=max(after_ns,response.seen_ns) if response is not None else after_ns
            evidence=listing_ready.ready(frame,serial,view,self.bounds(view),after_ns=boundary,
                capture_start_ns=capture['start_ns'],capture_end_ns=capture['end_ns'],
                expected_count=len(self.listing) if require_all_rows else None,escape_after=escape_after)
            if response is not None:evidence.update(response=response.receipt(),response_seen_ns=response.seen_ns,action_after_ns=after_ns)
            return evidence
        frame,_,evidence=self.wait(label,ready)
        self.windows[view]['directory']=directory
        evidence['row_paths']=[row['path'] for row in self.listing]
        (self.out/f'{label}-listing.json').write_text(json.dumps(evidence,indent=2)+'\n')
        return evidence
    def clipboard_transfer(self,name,view,path,payload,cut,removed=None):
        host=None;host_error=None
        def complete(frame,serial,requests):
            nonlocal host,host_error
            transfer=clipboard_completion.observe(serial[self.action_serial_offset:],requests,view,cut)
            if transfer is None:return False
            if not path.exists() or path.read_bytes()!=payload or (removed is not None and removed.exists()) or not self.painted(frame,serial,view):return False
            if host_error:raise RuntimeError(host_error)
            if host is None:
                try:host=clipboard_completion.verify_host(self.origin,transfer,self.out/f'{name}-HOST-job.json',len(payload))
                except Exception as error:
                    host_error=f'{type(error).__name__}: {error}';raise RuntimeError(host_error) from error
            return host
        return self.action(name,view,lambda:self.chord('ctrl','v'),complete,timeout=45)
    def browser(self,url="https://aluminos.test/assets/desktop-ux.html"):
        if not url.startswith("https://aluminos.test/assets/"):raise ValueError("owned browser fixture required")
        path=url.removeprefix("https://aluminos.test")
        self.open_launcher()
        frame,_,field=self.wait('browser-launcher-url-field',lambda f,s,r:oracle.launcher_address(f))
        before=frame;offset=len(self.s.serial());request_offset=len(self.s.requests());sent=self.now()
        x,y,w,h=field;self.click(x+w//2,y+h//2);self.chord('ctrl','a')
        self.type(url);self.key('ret')
        qmp=self.now()
        frame,ns,_=self.wait('ordinary-https',lambda f,s,r:f'GET {path} status=200' in r[request_offset:] and oracle.browser_content(f,oracle.body_bounds(oracle.focused_bounds(f))),45)
        created=re.findall(r'shell-created id=(\d+) view=(\d+)',self.s.serial()[offset:])
        if not created:raise ValueError('no independent native browser identity')
        app,view=map(int,created[-1]);bounds=oracle.focused_bounds(frame);self.windows[view]={'app':app,'view':view,'bounds':bounds,'role':'browser'}
        if view not in self.order:self.order.append(view)
        self.foreground=view
        record={'view':view,'expected_view':view,'sent_ns':sent,'capture_ns':ns,'qmp_accepted_ns':qmp,'qmp_accepted':True,
                'ack_ns':None,'new_window':True,'semantic_pixels':True,'operation_evidence':True,
                'changed_pixels':oracle.changed_pixels(before,frame,oracle.content(frame,self.body(view)))}
        record.update(oracle.qualify(record));record['google']='independent optional scenario, not run';return record
    def google(self):
        self.open_launcher();field=oracle.launcher_address(self.frame);before=self.frame
        offset=len(self.s.serial());sent=self.now();x,y,w,h=field
        self.click(x+w//2,y+h//2);self.chord('ctrl','a');self.type('https://www.google.com');self.key('ret')
        def loaded(frame,serial,requests):
            fresh=serial[offset:];created=re.findall(r'shell-created id=(\d+) view=(\d+)',fresh)
            if not created or not re.search(r'browser-response id=\d+ headers=200(?=\s|$)',fresh):return False
            body=oracle.body_bounds(oracle.focused_bounds(frame));data=oracle.region_bytes(frame,oracle.content(frame,body))
            return len({data[i:i+3] for i in range(0,len(data),3)})>32 and oracle.changed_pixels(before,frame,body)>4096
        frame,captured,_=self.wait('external-google',loaded,60)
        app,view=map(int,re.findall(r'shell-created id=(\d+) view=(\d+)',self.s.serial()[offset:])[-1])
        self.windows[view]={'app':app,'view':view,'bounds':oracle.focused_bounds(frame),'role':'browser','geometry':'measured'}
        self.foreground=view
        return {'external_network':True,'url_typed':'https://www.google.com','view':view,'sent_ns':sent,'capture_ns':captured,
                'action_to_content_upper_ms':(captured-sent)/1e6,'fresh_http200':True,'fresh_nonblank_content':True,
                'guest_crash':False,'manual_page_identity_review_required':True,
                'limitation':'Normal profile has no per-URL response ID; fresh HTTP200 and foreground page are correlated by scenario, not a Google golden image.'}
    def cleanup(self):
        outcomes=[]
        for view in sorted(self.windows,reverse=True):
            if view==getattr(self,'root',None) or view==1:continue
            if strict_stop.stopped(self):
                outcomes.append({'view':view,'closed':False,'blocked':True});continue
            try:self.close(view);outcomes.append({'view':view,'closed':True})
            except Exception as error:
                strict_stop.fail(self,error,'cleanup-close')
                outcomes.append({'view':view,'closed':False,'error':str(error)})
        return outcomes


def stage_subset(stages):
    known=('initial','launcher','browse','geometry','output','png','text','audio','audio-retirement','clipboard','browser','google','userflow','window-progress','compositor-progress','menus','http-cache','css-syntax','font-selection','cleanup')
    if stages is None:return tuple(name for name in known if name not in ('userflow','window-progress','compositor-progress','menus','http-cache','css-syntax','font-selection','audio-retirement'))
    requested=stages.split(',') if isinstance(stages,str) else list(stages)
    if any(name not in known for name in requested):raise ValueError('unknown workload stage')
    selected=set(requested)|{'initial','cleanup'}
    return tuple(name for name in known if name in selected)


def validate_stage_assets(frontend, stages):
    selected=set(stage_subset(stages))
    required={}
    if selected & {'window-progress','compositor-progress'}:
        required['browser-progress.html']='window-progress.js'
    if 'menus' in selected:
        required['context-menu.html']='context-menu.js'
    if 'css-syntax' in selected:
        required['css-syntax.html']='css-syntax.js'
    if 'font-selection' in selected:
        required['font-selection.html']='font-selection.js'
    base=(HERE/'fixtures/browser.html').read_bytes()
    for name,script in required.items():
        expected=base+b'<script>'+(HERE/'fixtures'/script).read_bytes()+b'</script>'
        path=Path(frontend)/'assets'/name
        if not path.is_file() or path.is_symlink() or path.read_bytes()!=expected:
            raise ValueError('selected stage requires prepared fixture: '+name)


def run(session,library,origin,output,stages=None):
    flow=Flow(session,library,origin,output)
    plan=[('initial','initial-library',flow.initial),('launcher','launcher-second-library',flow.launcher),
          ('browse','populated-browse',flow.browse),('geometry','title-drag-corner-resize',flow.geometry),('output','output-reflow-transactions',flow.output_modes),
          ('png','png-open-rotate-original-reopen',flow.png),('text','text-display-edit-attempt',flow.text),
          ('audio','audio-open-output-attempt',flow.audio),('audio-retirement','repeated-audio-retirement',flow.audio_retirement),('clipboard','clipboard-copy-move',flow.clipboard),
          ('browser','ordinary-https-browser',flow.browser),('google','external-google-independent',flow.google),('userflow','application-directory-image',flow.userflow),
          ('window-progress','independent-window-progress',lambda:window_progress.run(flow)),('compositor-progress','independent-compositor-progress',lambda:window_progress.run_compositor(flow)),('menus','context-menu-surfaces',lambda:menus.run(flow)),('http-cache','http-cache-correctness',lambda:http_cache.run(flow)),('css-syntax','css-syntax-correctness',lambda:css_syntax.run(flow)),('font-selection','font-selection-parity',lambda:font_selection.run(flow)),('cleanup','cleanup',flow.cleanup)]
    selected=stage_subset(stages)
    (flow.out/'workload-plan.json').write_text(json.dumps({'selected':selected,'skipped':[alias for alias,_,_ in plan if alias not in selected]},indent=2)+'\n')
    for alias,name,method in plan:
        if alias not in selected:continue
        invoked=not strict_stop.stopped(flow)
        try:flow.stage(name,method)
        except BaseException as error:
            strict_stop.fail(flow,error,'stage:'+name)
            if flow.stop.enabled:flow.stop.stages[alias]={'status':'failed','invoked':invoked}
            raise
        if flow.stop.enabled:flow.stop.stages[alias]={'status':flow.results[-1]['status'],'invoked':invoked}
    if flow.stop.enabled:flow.save()
    return json.loads((flow.out/'result.json').read_text())

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);sub=p.add_subparsers(dest='mode',required=True)
    prepare=sub.add_parser('prepare-backend');prepare.add_argument('--backend',required=True);prepare.add_argument('--frontend',required=True);prepare.add_argument('--output',required=True);prepare.add_argument('--port',type=int,required=True)
    execute=sub.add_parser('run');execute.add_argument('--session',type=Path,required=True);execute.add_argument('--library',type=Path,required=True);execute.add_argument('--origin',required=True);execute.add_argument('--output',type=Path,required=True)
    execute.add_argument('--stages',help='comma-separated subset; initial and cleanup always run')
    a=p.parse_args()
    if a.mode=='prepare-backend':print(json.dumps(prepare_backend(a.backend,a.frontend,a.output,a.port),indent=2))
    else:
        s=Session(json.loads(a.session.read_text()))
        try:print(json.dumps(run(s,a.library,a.origin,a.output,a.stages),indent=2))
        finally:s.close()
