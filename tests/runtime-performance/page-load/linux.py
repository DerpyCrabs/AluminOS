#!/usr/bin/env python3
"""Spark3 Linux4 collector: new stock browser/cache per cold trial, actual QMP display."""
import argparse, hashlib, json, os, pathlib, platform, re, shlex, socket, subprocess, time, urllib.request
from PIL import Image
from host_state import capture as capture_host_state
from visual_timing import VisualTimeline, navigation_events, CAPTURE_INTERVAL_MS
VM = pathlib.Path('/home/crab/Projects/AluminOS-linux-comparison')
GUEST = '/home/aluminos/linux-comparison'

def guest(args, **kwargs):
    return subprocess.run([str(VM/'recipe/ssh.sh'),shlex.join(args)],check=True,capture_output=True,**kwargs).stdout

class Qmp:
    def __init__(self, log):
        self.socket=socket.socket(socket.AF_UNIX);self.socket.settimeout(15);self.socket.connect(str(VM/'run/qmp.sock'))
        self.file=self.socket.makefile('rwb',buffering=0);self.log=log;self.sequence=0
        assert 'QMP' in json.loads(self.file.readline());self.call('qmp_capabilities')
    def call(self, command, arguments=None):
        self.sequence+=1;message={'execute':command,'arguments':arguments or {},'id':self.sequence}
        self.log.write(json.dumps({'ns':time.monotonic_ns(),'send':message})+'\n');self.log.flush()
        self.file.write((json.dumps(message)+'\n').encode())
        while True:
            result=json.loads(self.file.readline());self.log.write(json.dumps({'ns':time.monotonic_ns(),'receive':result})+'\n');self.log.flush()
            if result.get('id')==self.sequence:
                if 'error' in result: raise RuntimeError(result)
                return result['return']
    def close(self):self.file.close();self.socket.close()

def wd(method,path,payload=None):
    req=urllib.request.Request('http://127.0.0.1:18000'+path,method=method,
        data=None if payload is None else json.dumps(payload).encode(),headers={'Content-Type':'application/json'})
    with urllib.request.urlopen(req,timeout=150) as response: result=json.load(response)
    if isinstance(result.get('value'),dict) and 'error' in result['value']: raise RuntimeError(result)
    return result['value']

SCRIPT='return {width:innerWidth,height:innerHeight,dpr:devicePixelRatio,title:document.title,url:location.href,ready:document.readyState};'

def collect(output,page,trial):
    if platform.node() != 'spark-acb5':
        raise RuntimeError('Linux page-load measurements run only on spark-3')
    label=f'linux4-{page}-{trial:02}';directory=output/label;directory.mkdir()
    for name in ['affinity.json','linux-binaries.sha256','linux-binaries-check.txt']:
        (directory/name).write_bytes((output/name).read_bytes())
    remote=f'{GUEST}/runtime/goal1b/{output.name}/{label}'
    guest(['mkdir','-p',remote+'/cache',remote+'/config'])
    unit=f'aluminos-goal1b-{page}-{trial}-{os.getpid()}'
    args=['sudo','systemd-run','--collect',f'--unit={unit}','--uid=aluminos',f'--working-directory={GUEST}/build/bin',
        '--setenv=DISPLAY=:0',f'--setenv=XAUTHORITY={GUEST}/runtime/Xauthority','--setenv=FONTCONFIG_FILE=/res/fonts.conf',
        '--setenv=QT_QPA_PLATFORM=xcb','--setenv=QT_SCALE_FACTOR=1','--setenv=QT_AUTO_SCREEN_SCALE_FACTOR=0',
        f'--setenv=XDG_CONFIG_HOME={remote}/config',f'--setenv=XDG_CACHE_HOME={remote}/cache',
        '--setenv=XDG_RUNTIME_DIR=/home/aluminos/.al-run',f'{GUEST}/build/bin/WebDriver','--listen-address','127.0.0.1',
        '--force-cpu-painting','--certificate',f'{GUEST}/runtime/goal1b/ca.pem']
    (directory/'launch.json').write_text(json.dumps(args,indent=2)+'\n');guest(args)
    sid=None
    try:
        deadline=time.monotonic()+30
        while True:
            try: session=wd('POST','/session',{'capabilities':{}});break
            except (OSError,urllib.error.URLError):
                if time.monotonic()>deadline:raise
                time.sleep(.1)
        sid=session['sessionId'];base='/session/'+sid
        (directory/'session.json').write_text(json.dumps(session,indent=2)+'\n')
        rect=wd('POST',base+'/window/rect',{'x':30,'y':0,'width':962,'height':760})
        viewport=wd('POST',base+'/execute/sync',{'script':SCRIPT,'args':[]})
        # Adjust the authentic outer rectangle using the actual content dimensions.
        if [viewport['width'],viewport['height']] != [960,668]:
            rect=wd('POST',base+'/window/rect',{'x':30,'y':0,'width':rect['width']+960-viewport['width'],'height':rect['height']+668-viewport['height']})
            viewport=wd('POST',base+'/execute/sync',{'script':SCRIPT,'args':[]})
        assert [viewport['width'],viewport['height'],viewport['dpr']]==[960,668,1],viewport
        tree=guest(['env','DISPLAY=:0',f'XAUTHORITY={GUEST}/runtime/Xauthority','xwininfo','-root','-tree']).decode()
        windows=re.findall(r'\("Ladybird" "Ladybird"\)\s+(\d+)x(\d+)[+-]\d+[+-]\d+\s+\+(\d+)\+(\d+)',tree)
        assert len(windows)==1,tree
        width,height,left,top=map(int,windows[0]);assert width==960 and height>=668
        crop=(left,top+height-668,left+960,top+height)
        (directory/'xwininfo.txt').write_text(tree)
        (directory/'crop.json').write_text(json.dumps(crop))
        (directory/'geometry.json').write_text(json.dumps({'rect':rect,'viewport':viewport},indent=2)+'\n')
        wd('POST',base+'/url',{'url':'https://aluminos.test/page-load-blank'})
        blank=wd('POST',base+'/execute/sync',{'script':SCRIPT,'args':[]})
        assert blank['title']=='Ready' and blank['ready']=='complete',blank
        (directory/'blank.json').write_text(json.dumps(blank))
        (directory/'processes.txt').write_bytes(guest(['ps','-eo','pid,ppid,psr,comm,args']))
        url='https://aluminos.test/speedometer/' if page=='speedometer' else 'https://www.google.com/'
        backing = capture_host_state(int((VM/'run/qemu.pid').read_text()), directory/'backing-before.json')
        with (directory/'qmp.jsonl').open('w') as qlog, (directory/'samples.jsonl').open('w') as samples:
            q=Qmp(qlog)
            try:
                commands=navigation_events(url)
                q.call('input-send-event',{'events':commands[0]})
                # Allow address-editor activation before typing: on a fresh
                # VM immediate typing lost the initial 'h' (retained
                # resource-linux02/before-enter.png). This preparation is
                # before Enter and outside the measured navigation window.
                time.sleep(.05)
                for events in commands[1:-1]: q.call('input-send-event',{'events':events})
                timeline=VisualTimeline()
                def capture_frame(navigation=None):
                    shot=directory/'current.ppm';capture_begin=time.monotonic_ns()
                    q.call('screendump',{'filename':str(shot)})
                    stamp=time.monotonic_ns()
                    with Image.open(shot) as image:
                        assert image.size==(1024,768)
                        content=image.convert('RGB').crop(crop)
                        digest=hashlib.sha256(content.tobytes()).hexdigest()
                        colors=content.getcolors(content.width*content.height)
                        nonblank=len(colors)>32 and max(n for n,_ in colors)<content.width*content.height*.98
                        if timeline.observe(capture_begin,stamp,digest,nonblank,navigation):
                            image.save(directory/'final.png')
                    samples.write(json.dumps({'capture_begin_ns':capture_begin,'ns':stamp,'content_sha256':digest})+'\n');samples.flush()
                capture_frame()
                # Preserve the actual address-bar contents before Enter. A QMP
                # acknowledgement proves injection, not delivery to the GUI.
                with Image.open(directory/'current.ppm') as image:
                    image.save(directory/'before-enter.png')
                begin=time.monotonic_ns()
                q.call('input-send-event',{'events':commands[-1]})
                (directory/'navigation-action.json').write_text(json.dumps({'ns':begin,'events':commands[-1]})+'\n')
                while time.monotonic_ns()-begin < 120_000_000_000:
                    capture_frame(begin)
                    timing=timeline.result()
                    if timing is not None:
                        state=wd('POST',base+'/execute/sync',{'script':SCRIPT,'args':[]})
                        assert [state['width'],state['height'],state['dpr']]==[960,668,1],state
                        if state['url'].startswith('about:error'):
                            (directory/'rejected.json').write_text(json.dumps({'accepted':False,'reason':'explicit error page','state':state})+'\n')
                            raise RuntimeError('rejected: explicit browser error page')
                        ready=state['ready']=='complete' and (('Speedometer' in state['title'] and '/speedometer/' in state['url']) if page=='speedometer' else ('google.com' in state['url'] and state['title']=='Google'))
                        if ready:
                            result={'configuration':'linux4','page':page,'trial':trial,**timing,'state':state,'visual_review':'pending',
                                'diagnostic_profile_frequency_hz':0,'diagnostic_no_preflight_js':False}
                            (directory/'measurement.json').write_text(json.dumps(result,indent=2)+'\n')
                            capture_host_state(backing['pid'], directory/'backing-after.json', backing['starttime'])
                            print(json.dumps(result),flush=True);break
                    time.sleep(CAPTURE_INTERVAL_MS/1000)
                else:
                    state=wd('POST',base+'/execute/sync',{'script':SCRIPT,'args':[]})
                    (directory/'rejected.json').write_text(json.dumps({'accepted':False,
                        'reason':'no stable successful cold page load','state':state})+'\n')
                    raise TimeoutError('no stable successful cold page load')
            finally:q.close()
    finally:
        if sid is not None:
            try:wd('DELETE','/session/'+sid)
            except Exception:pass
        try:guest(['sudo','systemctl','stop',unit])
        except subprocess.CalledProcessError as error:
            (directory/'cleanup-error.json').write_text(json.dumps({'returncode':error.returncode,
                'stderr':error.stderr.decode(errors='replace')})+'\n')
            if error.returncode != 5: raise  # already-collected transient unit

if __name__=='__main__':
    if platform.node() != 'spark-acb5':
        raise RuntimeError('Linux page-load measurements run only on spark-3')
    p=argparse.ArgumentParser();p.add_argument('--output',type=pathlib.Path,required=True);p.add_argument('--page',choices=['google','speedometer'],required=True);p.add_argument('--trials',type=int,default=10)
    p.add_argument('--affinity',type=pathlib.Path,help='Authenticated affinity.json from this fresh QEMU launch')
    p.add_argument('--trial-start',type=int,default=1)
    a=p.parse_args();assert 1<=a.trials<=10 and 1<=a.trial_start<=10 and a.trial_start+a.trials<=11;a.output.mkdir(parents=True,exist_ok=True)
    expected=(json.loads(a.affinity.read_text()) if a.affinity else
        json.loads((pathlib.Path(__file__).parents[1]/'smp/stage6-linux4/acceptance.json').read_text())['affinity'])
    proc=pathlib.Path('/proc')/str(expected['pid'])
    assert (proc/'stat').read_text().split(') ',1)[1].split()[19]==expected['starttime']
    assert hashlib.sha256((proc/'cmdline').read_bytes()).hexdigest()==expected['command_sha256']
    assert hashlib.sha256(pathlib.Path(expected['exe']).read_bytes()).hexdigest()==expected['exe_sha256']
    actual={task.name:sorted(os.sched_getaffinity(int(task.name))) for task in (proc/'task').iterdir()}
    assert all(mask==expected['after'].get(tid,[9]) for tid,mask in actual.items()),actual
    (a.output/'affinity.json').write_text(json.dumps({'expected':expected,'actual':actual},indent=2)+'\n')
    assert int(guest(['nproc']).strip())==4
    reference=pathlib.Path('/home/crab/Projects/AluminOS-smp-evidence/linux4-guest/binaries.sha256').read_bytes()
    assert hashlib.sha256(reference).hexdigest()=='8816d6eb9abb98fbf6c166eccd754efb246bf08280f468e0ad455f421f00e4eb'
    (a.output/'linux-binaries.sha256').write_bytes(reference)
    (a.output/'linux-binaries-check.txt').write_bytes(guest(['sha256sum','-c','-'],input=reference))
    (a.output/'clock-before.txt').write_bytes(guest(['date','-u']))
    guest(['sudo','date','-u','-s',f'@{int(time.time())}'])
    (a.output/'clock-after.txt').write_bytes(guest(['date','-u']))
    for args in [('dpms','force','on'),('-dpms',),('s','off')]:
        guest(['env','DISPLAY=:0',f'XAUTHORITY={GUEST}/runtime/Xauthority','xset',*args])
    tunnel=subprocess.Popen([str(VM/'recipe/ssh.sh'),'-N','-L','127.0.0.1:18000:127.0.0.1:8000'],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    try:
        time.sleep(.2);assert tunnel.poll() is None
        for trial in range(a.trial_start,a.trial_start+a.trials):collect(a.output.resolve(),a.page,trial)
    finally:
        tunnel.terminate();tunnel.wait(timeout=10)
