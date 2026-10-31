#!/usr/bin/env python3
"""Physical launcher gate for the actual host-served Derp app in its native view.

Requires the linked UI embedding and typed app backend. This deliberately fails
when only a URL or the shell frontend mock succeeds. Teardown/media are separate
required gates and are never inferred from launch.
"""
import argparse,importlib.util,json,os,re,signal,subprocess,sys,time
sys.dont_write_bytecode = True
from pathlib import Path
_inputs_spec=importlib.util.spec_from_file_location("derp_native_inputs",Path(__file__).with_name("native_inputs.py"))
native_inputs=importlib.util.module_from_spec(_inputs_spec);_inputs_spec.loader.exec_module(native_inputs)
p=argparse.ArgumentParser();p.add_argument('--candidate',help='explicit ARM id@sha256; validated by the normal trial freezer');p.add_argument('output',type=Path);p.add_argument('--origin',default='http://127.0.0.1:31983');p.add_argument('--timeout',type=int,default=100);p.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64');native_inputs.add_arguments(p);a=p.parse_args()
try:native_environment,native_receipt=native_inputs.validate(a)
except (ValueError,OSError) as error:p.error(str(error))
if a.candidate and (a.target!='aarch64' or not re.fullmatch(r'[A-Za-z0-9_-]+@[0-9a-f]{64}',a.candidate)):
    p.error('--candidate requires an explicit ARM id@sha256')
candidate=(a.candidate or 'osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c') if a.target=='aarch64' else None
root=Path(__file__).resolve().parents[2];output=a.output.resolve()
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
oracle=load('shell_oracle',root/'scripts/shell_oracle.py')
ppm=load('display_parser',root/'tests/desktop-ux/oracle.py')
platform=load('native_platform',root/'apps/derp/native_platform.py')
display_extent=None
native=load('native_oracle',root/'apps/derp/native_oracle.py')
def rendered(captures,serial,popup=False):
    global display_extent
    if not captures:return False
    try:
        w,h,pixels=ppm.parse_ppm(captures[-1].read_bytes())
        overlay=oracle.match_overlay(w,h,pixels,serial,popup=popup)
        # Full raster population check for the ordinary client-required primary
        # page, whose sparse text need not hit the native8x8 body sampling grid.
        qualified=platform.display_ready(w,h,serial) and overlay and native.primary_content_rendered(w,h,pixels)
        if qualified:display_extent=(w,h)
        return qualified
    except (ValueError,OSError):return False
if a.target=='aarch64' and os.uname().machine!='aarch64':raise SystemExit('ARM KVM runner required')
if not any(output.is_relative_to(root/name) for name in ('target','artifacts')):raise SystemExit('checkout-root ignored output required')
output.mkdir(parents=True,exist_ok=False)
command=['cargo','+nightly-2026-10-26','xtask','run','--target',a.target,'--case','browser-gpu','--timeout',str(a.timeout)]
environment=dict(os.environ,CARGO_BUILD_JOBS='4',ALUMINOS_SHELL='1',ALUMINOS_DERP_ORIGIN=a.origin)
native_inputs.apply(environment,native_environment)
# This gate qualifies ordinary frozen inputs, never an ambient trial candidate.
environment.pop('ALUMINOS_X86_BROWSER_CANDIDATE',None)
environment.pop('ALUMINOS_X86_TRIAL_STORE',None)
if a.target=='aarch64':environment['ALUMINOS_ARM_BROWSER_CANDIDATE']=candidate
else:environment.pop('ALUMINOS_ARM_BROWSER_CANDIDATE',None)
(output/'command.json').write_text(json.dumps({'command':command,'origin':a.origin,'target':a.target,'candidate':candidate,'trial_store':environment.get('ALUMINOS_ARM_TRIAL_STORE') if candidate else None,'native_inputs':native_receipt},indent=2))
def click(control,x,y):
    axis=lambda name,value:{'type':'abs','data':{'axis':name,'value':value}}
    button=lambda down:{'type':'btn','data':{'down':down,'button':'left'}}
    if display_extent is None:raise ValueError('physical input requires actual native scanout/viewport')
    px,py=platform.pointer(x,y,*display_extent)
    events=[[axis('x',px),axis('y',py),button(True)],[button(False)]]
    with control.open('a') as sink:
        for batch in events:sink.write(json.dumps(batch)+'\n')
process=None;boot=None;start=time.monotonic();phase=0;phase_time=start;result={'launch':False,'native_lifecycle_acceptance':False,'native_media_acceptance':False,'library_content_ready':False}
try:
    with (output/'session.log').open('w') as log:
        process=subprocess.Popen(command,cwd=root,env=environment,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
        while time.monotonic()-start<a.timeout+180:
            transcript=(output/'session.log').read_text()
            if boot is None:
                match=re.search(r'Boot evidence: (.+)',transcript)
                if match:boot=Path(match.group(1));result['guest']=str(boot)
            if boot:
                serial=(boot/'serial.log').read_text(errors='replace') if (boot/'serial.log').exists() else ''
                captures=sorted(boot.glob('browser-google-*.ppm'))
                if phase==0 and 'shell-start status=0' in serial and rendered(captures,serial):
                    click(boot/'google-input.jsonl',85,20);phase=1;phase_time=time.monotonic()
                elif phase==1 and rendered(captures,serial,popup=True):
                    # The committed launcher has the same finite tile position in the admitted modes.
                    click(boot/'google-input.jsonl',180,310);phase=2;phase_time=time.monotonic();result['physical_launcher_sent']=True
                elif phase==1 and time.monotonic()-phase_time>20:
                    raise AssertionError('physical launcher did not render popup with source/output proof')
                elif phase==2:
                    match=re.search(r'derp-native launch view=(\d+) status=0 producer=1',serial)
                    if match:
                        view=int(match[1]);assert view>=3,'singleton browser was reused'
                        result['view']=view;phase=3;phase_time=time.monotonic()
                    if time.monotonic()-phase_time>30:raise AssertionError('physical launcher did not instantiate an independent native app view')
                elif phase==3:
                    view=result['view']
                    requests=(boot/'https/requests.log').read_text() if (boot/'https/requests.log').exists() else ''
                    if native.launch_prerequisites(serial,requests,view) and captures:
                        try:w,h,pixels=ppm.parse_ppm(captures[-1].read_bytes())
                        except (OSError,ValueError):continue
                        if platform.display_ready(w,h,serial) and native.library_rows_rendered(w,h,pixels,requests) and oracle.match_body(w,h,pixels,serial,view=view) and oracle.match_overlay(w,h,pixels,serial):
                            result['launch']=True;result['ready']=True;result['library_content_ready']=True;result['display_extent']=[w,h]
                            result['module_assets_200']=len(native.module_assets(requests))
                            result['captures']=[str(path) for path in captures]
                            break
                    if time.monotonic()-phase_time>35:raise AssertionError('independent app view did not complete native ready and render source/output body proof')
            if process.poll() is not None:raise RuntimeError('guest exited before native app gate; inspect retained session')
            time.sleep(.2)
        else:raise TimeoutError('native app launch gate timed out')
except Exception as error:result['error']=str(error);raise
finally:
    if process and process.poll() is None:
        os.killpg(process.pid,signal.SIGTERM)
        try:process.wait(timeout=5)
        except subprocess.TimeoutExpired:os.killpg(process.pid,signal.SIGKILL);process.wait()
    result['elapsed_seconds']=round(time.monotonic()-start,3)
    (output/'result.json').write_text(json.dumps(result,indent=2)+'\n')
