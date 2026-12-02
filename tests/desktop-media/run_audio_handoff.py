#!/usr/bin/env python3
"""Physical real Derp audio close/reopen and device handoff probe on ARM.

Use the authenticated shortcuts-only frontend and four-file acceptance list.
The separate handoff_oracle.py qualifies serial/WAV/restored/final output.
This probe never grants video or full combined acceptance.
"""
import argparse,importlib.util,json,os,re,signal,subprocess,time,sys,shutil
sys.dont_write_bytecode=True
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('output',type=Path);p.add_argument('--origin',default='http://127.0.0.1:31983');p.add_argument('--timeout',type=int,default=100);a=p.parse_args()
root=Path(__file__).resolve().parents[2];output=a.output.resolve()
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
oracle=load('shell_oracle',root/'scripts/shell_oracle.py')
ppm=load('display_parser',root/'scripts/test-display.py')
native=load('native_oracle',root/'tests/desktop-media/native_oracle.py')
def rendered(captures,serial,popup=False):
    if not captures:return False
    try:
        w,h,pixels=ppm.parse(captures[-1].read_bytes())
        overlay=oracle.match_overlay(w,h,pixels,serial,popup=popup)
        # Full raster population check for the ordinary client-required primary
        # page, whose sparse text need not hit the native8x8 body sampling grid.
        colors={pixels[(y*w+x)*3:(y*w+x)*3+3] for y in range(130,180) for x in range(50,500)}
        return overlay and len(colors)>8
    except (ValueError,OSError):return False
if os.uname().machine!='aarch64':raise SystemExit('ARM runner required')
if not any(output.is_relative_to(root/name) for name in ('target','artifacts')):raise SystemExit('checkout-root ignored output required')
output.mkdir(parents=True,exist_ok=False)
command=['cargo','+nightly-2026-10-26','xtask','run','--target','aarch64','--case','browser-desktop-media','--timeout',str(a.timeout)]
environment=dict(os.environ,CARGO_BUILD_JOBS='2',ALUMINOS_SHELL='1',ALUMINOS_DERP_ORIGIN=a.origin,ALUMINOS_ARM_BROWSER_CANDIDATE='osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c')
(output/'command.json').write_text(json.dumps({'command':command,'origin':a.origin},indent=2))
def click(control,x,y):
    axis=lambda name,value:{'type':'abs','data':{'axis':name,'value':value}}
    button=lambda down:{'type':'btn','data':{'down':down,'button':'left'}}
    events=[[axis('x',round(x*32767/1023)),axis('y',round(y*32767/767)),button(True)],[button(False)]]
    with control.open('a') as sink:
        for batch in events:sink.write(json.dumps(batch)+'\n')
def keyevents(control, sequence):
    with control.open('a') as sink:
        for name,down in sequence:
            sink.write(json.dumps([{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}])+'\n')
process=None;boot=None;start=time.monotonic();phase=0;phase_time=start;result={'launch':False,'native_lifecycle_acceptance':False,'native_media_acceptance':False}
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
                    click(boot/'desktop-media-input.jsonl',85,20);phase=1;phase_time=time.monotonic()
                elif phase==1 and rendered(captures,serial,popup=True):
                    # Exact1024x768 committed shell CSS: second launcher tile.
                    click(boot/'desktop-media-input.jsonl',180,310);phase=2;phase_time=time.monotonic();result['physical_launcher_sent']=True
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
                        try:w,h,pixels=ppm.parse(captures[-1].read_bytes())
                        except (OSError,ValueError):continue
                        if oracle.match_body(w,h,pixels,serial,view=view) and oracle.match_overlay(w,h,pixels,serial):
                            result['launch']=True;result['ready']=True
                            result['module_assets_200']=len(native.module_assets(requests))
                            result['captures']=[str(path) for path in captures]
                            click(boot/'desktop-media-input.jsonl',200,368)
                            result['physical_audio_open_sent']=True;phase=4;phase_time=time.monotonic()
                    if time.monotonic()-phase_time>35:raise AssertionError('independent app view did not complete native ready and render source/output body proof')
                elif phase==4:
                    match=re.search(r'AUDIO-CONSUMER begin worker=(\d+) rate=48000 channels=2',serial)
                    if match:
                        if 'audio_begin_at' not in result:result['audio_begin_at']=time.monotonic();result['old_worker']=int(match[1])
                        if time.monotonic()-result['audio_begin_at']>.8:
                            keyevents(boot/'desktop-media-input.jsonl',[('ctrl',True),('w',True),('w',False),('ctrl',False)])
                            result['physical_close_sent']=True;phase=5;phase_time=time.monotonic()
                    if time.monotonic()-phase_time>35:raise AssertionError('actualaudio didnotbegin')
                elif phase==5:
                    if 'derp-native closed view=4 result=Ok(())' in serial:
                        if 'closed_at' not in result:result['closed_at']=time.monotonic()
                        result['native_closed4']=True
                        oldclose=('AUDIO-CONSUMER close worker='+str(result['old_worker'])+' ') in serial
                        if oldclose and time.monotonic()-result['closed_at']>2 and captures:
                            try:w,h,pixels=ppm.parse(captures[-1].read_bytes())
                            except (OSError,ValueError):continue
                            if oracle.match_body(w,h,pixels,serial,view=3):
                                shutil.copyfile(captures[-1],output/'restored-root.ppm');result['restored_root_pixels']=True
                                keyevents(boot/'desktop-media-input.jsonl',[('ctrl',True),('shift',True),('t',True),('t',False),('shift',False),('ctrl',False)])
                                result['physical_reopen_sent']=True;phase=6;phase_time=time.monotonic()
                    if time.monotonic()-phase_time>25:raise AssertionError('audio window/worker/root didnotretire; retain exact state')
                elif phase==6:
                    match=re.search(r'derp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=true',serial)
                    if match and ('derp-native ready view='+match[1]) in serial:
                        result['reopen_view']=int(match[1]);result['reopen_app']=int(match[2]);assert result['reopen_view']>4 and result['reopen_app']==3,'sameApp/freshView contract'
                        begins=re.findall(r'AUDIO-CONSUMER begin worker=(\d+) rate=(\d+) channels=(\d+)',serial)
                        if len(begins)<2 and time.monotonic()-phase_time>5 and not result.get('physical_reopen_play_sent'):
                            click(boot/'desktop-media-input.jsonl',210,410);result['physical_reopen_play_sent']=True
                        if len(begins)>=2 and time.monotonic()-phase_time>12 and captures:
                            result['old_worker_closed']=('AUDIO-CONSUMER close worker='+str(result['old_worker'])+' ') in serial
                            result['begins']=begins;assert int(begins[1][0])!=result['old_worker'],'callback worker identity reused'
                            result['latest_capture']=str(captures[-1]);break
                    if time.monotonic()-phase_time>30:raise AssertionError('CtrlShiftT didnotready reopened app/audio')
            if process.poll() is not None:raise RuntimeError('guest exited before native app gate; inspect retained session')
            time.sleep(.2)
        else:raise TimeoutError('native app launch gate timed out')
except Exception as error:result['error']=str(error);raise
finally:
    if process and process.poll() is None and boot is not None:
        (boot/'desktop-media-stop').write_text('physical native-launch checkpoint; media remains unverified\n')
        try:process.wait(timeout=15)
        except subprocess.TimeoutExpired:pass
    if process and process.poll() is None:
        os.killpg(process.pid,signal.SIGTERM)
        try:process.wait(timeout=5)
        except subprocess.TimeoutExpired:os.killpg(process.pid,signal.SIGKILL);process.wait()
    result['elapsed_seconds']=round(time.monotonic()-start,3)
    (output/'result.json').write_text(json.dumps(result,indent=2)+'\n')
