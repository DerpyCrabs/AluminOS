#!/usr/bin/env python3
"""Real ARM guest page/input diagnostic; explicitly not native app acceptance."""
import argparse,json,os,re,signal,subprocess,time
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('output',type=Path);p.add_argument('--origin',default='http://127.0.0.1:31983');p.add_argument('--root',action='store_true');a=p.parse_args()
root=Path(__file__).resolve().parents[2];output=a.output.resolve()
if 'target' not in output.parts and 'artifacts' not in output.parts:raise SystemExit('ignored output required')
if os.uname().machine!='aarch64':raise SystemExit('ARM runner required')
output.mkdir(parents=True,exist_ok=False)
command=['cargo','+nightly-2026-10-26','xtask','run','--target','aarch64','--case','browser-google','--timeout','100']
env=dict(os.environ,CARGO_BUILD_JOBS='4',ALUMINOS_DERP_ORIGIN=a.origin,ALUMINOS_ARM_BROWSER_CANDIDATE='osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c')
if a.root:env['ALUMINOS_DERP_ROOT']='1'
(output/'command.json').write_text(json.dumps({'command':command,'origin':a.origin,'document':'root' if a.root else 'desktop'},indent=2))
def key(name,down):return {'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}
process=None;result={'native_acceptance':False};started=time.monotonic();boot=None;sent=False
try:
    with (output/'session.log').open('w') as log:
        process=subprocess.Popen(command,cwd=root,env=env,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
        while time.monotonic()-started<180:
            transcript=(output/'session.log').read_text()
            if boot is None:
                match=re.search(r'Boot evidence: (.+)',transcript)
                if match:boot=Path(match.group(1));result['guest']=str(boot)
            if boot:
                serial=(boot/'serial.log').read_text(errors='replace') if (boot/'serial.log').exists() else ''
                if not sent and (('Home - Media Server' in serial or 'DERP DOM' in serial) if a.root else ('Library' in serial)) and '"readyState":"complete"' in serial:
                    # Real keyboard path: native chrome/IME, no synthetic DOM event.
                    events=[[key('ctrl',True),key('l',True),key('l',False),key('ctrl',False)],[key('end',True),key('end',False)]]
                    events += [[key('backspace',True),key('backspace',False)] for _ in range(7)]
                    events += [[key('ret',True),key('ret',False)]]
                    if a.root:
                        time.sleep(3)
                        def axis(name,value):return {'type':'abs','data':{'axis':name,'value':value}}
                        def button(down):return {'type':'btn','data':{'down':down,'button':'left'}}
                        events=[[axis('x',round(300*32767/1023)),axis('y',round(206*32767/767)),button(True)],[button(False)],[key('ret',True),key('ret',False)]]
                    with (boot/'google-input.jsonl').open('a') as control:
                        for batch in events:control.write(json.dumps(batch)+'\n')
                    sent=True;result['physical_navigation_sent']=True
                if sent and (('?viewing=arm-notes.txt' in serial) if a.root else ('url navigate=https://aluminos.test/ accepted' in serial)):
                    requests=(boot/'https/requests.log').read_text() if (boot/'https/requests.log').exists() else ''
                    if (('DERP GET /api/files/text?path=arm-notes.txt status=200' in requests) if a.root else ('DERP GET / status=200' in requests and '"url":"https://aluminos.test/","readyState":"complete"' in serial)):
                        result['actual_text_file_opened' if a.root else 'root_document_after_physical_input']=True
                        result['module_assets_200']=len(re.findall(r'DERP GET /assets/.+ status=200',requests))
                        assert result['module_assets_200']>=10,'incomplete real module graph'
                        assert 'https start error=Capacity' not in serial,'native request fan-out regression'
                        time.sleep(4) # retain a rendered QMP capture after the completed document
                        result['captures']=[str(x) for x in sorted(boot.glob('browser-google-*.ppm'))]
                        assert result['captures'],'missing actual guest raster'
                        break
            if process.poll() is not None:raise RuntimeError('guest diagnostic exited before page/input evidence; inspect session.log')
            time.sleep(.2)
        else:raise TimeoutError('real page/input outcome not observed')
except Exception as error:
    result['error']=str(error);raise
finally:
    if process and process.poll() is None:
        os.killpg(process.pid,signal.SIGTERM)
        try:process.wait(timeout=5)
        except subprocess.TimeoutExpired:os.killpg(process.pid,signal.SIGKILL);process.wait()
    result['elapsed_seconds']=round(time.monotonic()-started,3)
    (output/'result.json').write_text(json.dumps(result,indent=2)+'\n')
