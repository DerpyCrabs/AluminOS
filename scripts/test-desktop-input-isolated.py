#!/usr/bin/env python3
"""Native GTK/XTest regression in a private X server AND network namespace.

Never attaches to an existing display, QMP socket, service or VM. Requires a
frozen local-desktop image, native emulator/backend and private Xvfb/xdotool.
"""
import sys
sys.dont_write_bytecode=True
import argparse,hashlib,json,os,re,secrets,shutil,socket,struct,subprocess,time
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
DISPLAY=':199'
def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def save(path,value):path.write_text(json.dumps(value,indent=2)+'\n')
def pin(key):return next(s.split('=',1)[1] for s in (ROOT/'xtask/dependencies.txt').read_text().splitlines() if s.startswith(key+'='))
def isolated_environment(out,source):
    env=dict(source)
    for key in ('WAYLAND_DISPLAY','DBUS_SESSION_BUS_ADDRESS','LD_PRELOAD','LD_AUDIT','ALUMINOS_DERP_ORIGIN'):
        env.pop(key,None)
    env.update(DISPLAY=DISPLAY,GDK_BACKEND='x11',GDK_SCALE='1',GDK_DPI_SCALE='1',
        XAUTHORITY=str(out/'Xauthority'),XDG_RUNTIME_DIR=str(out/'runtime'),
        XDG_CACHE_HOME=str(out/'cache'),XDG_CONFIG_HOME=str(out/'config'),
        XDG_DATA_HOME=str(out/'data'),NO_AT_BRIDGE='1',GTK_USE_PORTAL='0',GSETTINGS_BACKEND='memory')
    return env
def namespace_guard(parent_fd):
    if parent_fd is None or os.fstat(parent_fd).st_ino==Path('/proc/self/ns/net').stat().st_ino:
        raise ValueError('private network namespace required before spawning anything')
def mode_geometry_matches(serial,width,height,frame_size):
    viewports=re.findall(r'Shell viewport view=2 width=(\d+) height=(\d+)(?=\s|$)',serial)
    return (frame_size==(width,height) and bool(viewports)
        and tuple(map(int,viewports[-1]))==(width,height)
        and re.search(rf'output-mode width={width} height={height}(?=\s|$)',serial) is not None)

KVM_CPU='host,migratable=off,invtsc=on,vmware-cpuid-freq=on,tsc-deadline=on,enforce'
TCG_CPU='Nehalem-v1,tcg-tsc-deadline=on,tcg-tsc-deadline-smp=on,tsc-deadline=on,tsc-frequency=1000000000,rdrand=on,enforce'
def launch_profile(contract):
    fields=dict(line.split('=',1) for line in contract.splitlines() if '=' in line)
    accelerator=fields.get('accelerator','tcg')
    if fields.get('cpus')!='4' or fields.get('memory')!='8192MiB':raise ValueError('closed desktop geometry required')
    if (accelerator,fields.get('cpu')) not in (('kvm',KVM_CPU),('tcg',TCG_CPU)):
        raise ValueError('unsupported desktop CPU/accelerator combination')
    return accelerator,fields['cpu']

class Qmp:
    def __init__(self,path,log):
        self.s=socket.socket(socket.AF_UNIX);self.s.settimeout(10);self.s.connect(str(path));self.f=self.s.makefile('rwb');self.log=log;self.seq=0
        self.read();self.call('qmp_capabilities')
    def read(self):
        row=json.loads(self.f.readline())
        with self.log.open('a') as f:f.write(json.dumps({'received':row,'ns':time.monotonic_ns()})+'\n')
        return row
    def call(self,name,args=None):
        self.seq+=1;request={'execute':name,'arguments':args or {},'id':self.seq}
        with self.log.open('a') as f:f.write(json.dumps({'sent':request,'ns':time.monotonic_ns()})+'\n')
        self.f.write(json.dumps(request).encode()+b'\n');self.f.flush()
        while True:
            row=self.read()
            if row.get('id')==self.seq:
                if 'error' in row:raise RuntimeError(row)
                return row['return']
    def close(self):
        try:self.f.close()
        except OSError:pass  # Guest fatal/closed socket must not skip child cleanup.
        finally:self.s.close()

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('image',type=Path);p.add_argument('output',type=Path)
    for name in ('qemu','backend','frontend','media','tools','roms'):
        p.add_argument('--'+name,type=Path,required=True)
    p.add_argument('--expect-backlog',action='store_true')
    p.add_argument('--qemu-kind',choices=('audio','input'),default='input')
    p.add_argument('--gtk-scale',type=int,choices=(1,2),default=1)
    p.add_argument('--startup-only',action='store_true',help='verify automatic native Library and real GTK input')
    p.add_argument('--window-size',type=int,nargs=2,metavar=('WIDTH','HEIGHT'),help='physical guest size for isolated native-pixel startup')
    p.add_argument('--inside',action='store_true',help=argparse.SUPPRESS)
    a=p.parse_args();out=a.output.resolve();image=a.image.resolve()
    if not any(out.is_relative_to(ROOT/d) for d in ('target','artifacts')):raise ValueError('ignored output required')
    if not a.inside:
        with open('/proc/self/ns/net','rb') as parent:
            env=dict(os.environ,ALUMINOS_ISOLATION_PARENT_NET_FD=str(parent.fileno()))
            return subprocess.call(['unshare','--user','--map-root-user','--net','--',sys.executable,'-B',str(Path(__file__).resolve()),*sys.argv[1:],'--inside'],env=env,pass_fds=(parent.fileno(),))
    inherited=os.environ.get('ALUMINOS_ISOLATION_PARENT_NET_FD')
    parent_fd=int(inherited) if inherited is not None else None
    namespace_guard(parent_fd)
    out.mkdir(parents=True,exist_ok=False);(out/'runtime').mkdir(mode=0o700)
    shutil.copyfile(__file__,out/'executed-helper.py')
    subprocess.run(['ip','link','set','lo','up'],check=True)
    assert not Path('/tmp/.X199-lock').exists(),'refuse an existing X server'
    env=isolated_environment(out,os.environ)
    env['GDK_SCALE']=str(a.gtk_scale)
    env['LD_LIBRARY_PATH']=str(a.tools.resolve()/'usr/lib')
    env['NODE_ENV']='production'
    for name in ('qemu','backend','frontend','media','tools','roms'):setattr(a,name,getattr(a,name).resolve())
    expected_qemu=pin('qemu_x86_desktop_'+a.qemu_kind+'_binary')
    assert sha(a.qemu)==expected_qemu
    assert 'qemu-sha256='+expected_qemu in (image/'fat/launch-contract').read_text()
    accelerator,cpu=launch_profile((image/'fat/launch-contract').read_text())
    original=json.loads((image/'local-desktop-original-manifest.json').read_text())
    for name,row in original['files'].items():assert sha(image/'fat'/name)==row['sha256'],name
    save(out/'inputs.json',{'image':original,'qemu':sha(a.qemu),'backend':sha(a.backend),
        'xvfb':sha(a.tools/'usr/bin/Xvfb'),'xdotool':sha(a.tools/'usr/bin/xdotool'),
        'frontend':{str(f.relative_to(a.frontend)):sha(f) for f in sorted(a.frontend.rglob('*')) if f.is_file()}})
    shutil.copytree(image/'fat',out/'fat');shutil.copytree(image/'https',out/'https')
    for name in ('https-root.der','https-nonce'):assert (out/'https'/name).read_bytes()==(out/'fat'/name).read_bytes()
    (out/'fat/boot-time').chmod(0o600);(out/'fat/boot-time').write_bytes(struct.pack('<Q',int(time.time())))
    shutil.copytree(a.frontend,out/'dist/client');shutil.copytree(a.media,out/'library')
    (out/'workspace').mkdir()
    config={'port':31983,'mediaDirs':[{'path':str(out/'library'),'name':'Media'},
        {'path':str(out/'workspace'),'name':'Workspace'}],'dataPath':str(out/'state')}
    save(out/'config.json',config)
    code=ROOT/'toolchains/firmware/evidence/artifacts/OVMF_CODE_4M.no-net.fd'
    template=ROOT/'toolchains/firmware/evidence/artifacts/OVMF_VARS_4M.no-net.fd'
    assert sha(code)==pin('OVMF_CODE_4M.no-net.fd') and sha(template)==pin('OVMF_VARS_4M.fd')
    shutil.copyfile(code,out/'CODE.fd');shutil.copyfile(template,out/'VARS.fd')
    subprocess.run([sys.executable,'-B',str(ROOT/'board/qemu-q35/spcr.py'),str(out)],check=True)
    auth=out/'Xauthority';auth.touch(mode=0o600)
    subprocess.run(['xauth','-f',str(auth),'add',DISPLAY,'.',secrets.token_hex(16)],check=True,env=env)
    children=[];q=None;result={'qualified':False,'expected_negative':a.expect_backlog};serial=out/'serial.log'
    def spawn(name,args,environment=env):
        log=(out/(name+'.log')).open('wb')
        child=subprocess.Popen(args,cwd=out,env=environment,stdout=log,stderr=subprocess.STDOUT);log.close();children.append(child);return child
    def wait_for(condition,seconds,label):
        deadline=time.monotonic()+seconds
        while not condition():
            if any(c.poll() is not None for c in children):raise RuntimeError('owned child exited: '+label)
            if time.monotonic()>deadline:raise TimeoutError(label)
            time.sleep(.05)
    def text():return serial.read_text(errors='replace') if serial.exists() else ''
    try:
        xvfb=spawn('xvfb',[str(a.tools/'usr/bin/Xvfb'),DISPLAY,'-screen','0','5120x3200x24','-nolisten','tcp','-auth',str(auth)])
        xdo=a.tools/'usr/bin/xdotool'
        wait_for(lambda:Path('/tmp/.X11-unix/X199').exists(),10,'private X server')
        spawn('backend',[str(a.backend),'--production','--config-path',str(out/'config.json')])
        fixture_env=dict(env,ALUMINOS_DERP_ORIGIN='http://127.0.0.1:31983')
        shutil.copyfile(ROOT/'xtask/https_fixture.py',out/'fixture.py')
        (out/'https/ready').unlink(missing_ok=True)
        spawn('fixture',[sys.executable,'-B',str(out/'fixture.py'),'serve_desktop_media',str(out/'https')],fixture_env)
        wait_for(lambda:(out/'https/ready').exists(),10,'private HTTPS fixture')
        args=[str(a.qemu),'-machine','pc-q35-8.2,acpi=on','-accel',accelerator,'-cpu',cpu,
            '-device','isa-debug-exit,iobase=0xf4,iosize=0x04','-m','8192M','-smp','4','-display','gtk,zoom-to-fit=on','-monitor','none','-nic','none','-no-reboot',
            '-drive',f'if=pflash,format=raw,readonly=on,file={out}/CODE.fd','-drive',f'if=pflash,format=raw,file={out}/VARS.fd',
            '-drive',f'if=none,id=esp,format=raw,readonly=on,file=fat:ro:{out}/fat','-device','virtio-blk-pci,drive=esp',
            '-device','virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off','-vga','none',
            '-device','virtio-keyboard-pci,disable-legacy=on,disable-modern=off','-device','virtio-tablet-pci,disable-legacy=on,disable-modern=off',
            '-audiodev',f'wav,id=audio0,path={out}/audio.wav','-device','virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off',
            '-netdev','user,id=net0','-device','virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=',
            '-L',str(a.roms),'-qmp',f'unix:{out}/qmp.sock,server=on,wait=off','-trace','enable=virtio_input_queue_full','-name','ISOLATED input regression']+(out/'uart.args').read_text().splitlines()
        save(out/'argv.json',args)
        with serial.open('wb') as log,(out/'qemu-error.log').open('wb') as error:
            vm=subprocess.Popen(args,cwd=out,env=env,stdout=log,stderr=error);children.append(vm)
        wait_for(lambda:(out/'qmp.sock').exists(),15,'own QMP')
        q=Qmp(out/'qmp.sock',out/'qmp.jsonl')
        result['acceleration']=q.call('query-kvm')
        assert result['acceleration']['enabled']==(accelerator=='kvm')
        def capture(name):
            path=out/(name+'.png');q.call('screendump',{'filename':str(path),'format':'png'});return path
        def xd(*commands):return subprocess.check_output([str(xdo),*map(str,commands)],env=env,text=True).strip()
        wait_for(lambda:'shell-start status=0' in text() and 'shell-overlay view=2' in text(),90,'native shell')
        ids=xd('search','--onlyvisible','--pid',vm.pid).splitlines();window=ids[-1]
        save(out/'x11-windows.json',{identity:{'geometry':xd('getwindowgeometry','--shell',identity),'name':xd('getwindowname',identity)} for identity in ids})
        xd('windowfocus',window)
        def virtual_screen(name):
            subprocess.run([sys.executable,'-B','-c',
                'from PIL import ImageGrab;ImageGrab.grab(xdisplay=":199").save(__import__("sys").argv[1])',
                str(out/(name+'.png'))],env=env,check=True)
        def resize(width,height):
            start=len(text());xd('windowsize',window,width*a.gtk_scale,(height+27)*a.gtk_scale)
            def painted():
                from PIL import Image
                from shell_oracle import match_overlay,proofs
                im=Image.open(capture(f'mode-wait-{width}x{height}')).convert('RGB');fresh=text()[start:]
                overlays=list(proofs(fresh,'overlay'))
                return (mode_geometry_matches(fresh,width,height,im.size) and overlays
                    and (0,0,width,40) in overlays[-1][4]
                    and match_overlay(im.width,im.height,im.tobytes(),fresh))
            wait_for(painted,20,'actual mode, viewport and repainted scanout')
            capture(f'mode-{width}x{height}')
        def click(x,y):
            xd('mousemove','--window',window,x*a.gtk_scale,(y+27)*a.gtk_scale);time.sleep(.08);xd('click','1')
        if a.startup_only:
            from PIL import Image
            from shell_oracle import match_body,match_overlay,proofs
            def library_ready():
                serial_text=text();image=Image.open(capture('library-wait')).convert('RGB')
                bodies=[p for p in proofs(serial_text) if p[0]==3]
                if not bodies:return False
                regions=bodies[-1][4];left=min(r[0] for r in regions);top=min(r[1] for r in regions)
                right=max(r[0]+r[2] for r in regions);bottom=max(r[1]+r[3] for r in regions)
                # Real folder/file icons below toolbar; Loading/chrome cannot
                # satisfy this even if an early body has been published.
                icons=image.crop((left,max(top+110,0),min(left+70,right),bottom))
                blue=sum(1 for r,g,b in icons.getdata() if b>100 and g>70 and r<80)
                return ('shell-local-desktop root=Ok(())' in serial_text
                    and 'derp-native launch view=3 status=0 producer=1' in serial_text
                    and 'DERP GET /api/files?virtual_browser=true&dir=&offset=0 status=200' in (out/'fixture.log').read_text(errors='replace')
                    and blue>=12 and match_body(image.width,image.height,image.tobytes(),serial_text,view=3)
                    and match_overlay(image.width,image.height,image.tobytes(),serial_text))
            wait_for(library_ready,60,'automatic populated native Library')
            capture('initial-populated-library')
            if a.window_size:
                resize(*a.window_size)
                wait_for(library_ready,20,'populated Library after native mode change')
            native_image=Image.open(capture('automatic-library')).convert('RGB')
            if a.gtk_scale==1:
                # The GUI must display guest pixels 1:1, not interpolate a
                # lower-resolution image. Xvfb has no compositor or WM borders;
                # the GTK menu is exactly27 physical pixels in this profile.
                virtual_screen('native-pixel-display')
                geometry=dict(line.split('=',1) for line in xd('getwindowgeometry','--shell',window).splitlines())
                x,y=int(geometry['X']),int(geometry['Y'])+27
                screen=Image.open(out/'native-pixel-display.png').convert('RGB')
                shown=screen.crop((x,y,x+native_image.width,y+native_image.height))
                assert shown.tobytes()==native_image.tobytes(),'GTK enlarged, filtered or cropped native framebuffer'
                result['host_pixels_equal_guest']=True
            started=time.monotonic();click(136,20)
            def popup_ready():
                image=Image.open(capture('startup-popup')).convert('RGB')
                return image.getpixel((20,60))==(27,41,60) and image.getpixel((20,450))==(27,41,60)
            wait_for(popup_ready,5,'real GTK launcher click')
            result.update(qualified=True,native_library=True,gtk_click_seconds=time.monotonic()-started)
            q.call('quit');assert vm.wait(timeout=10)==0;result['qmp_quit_ack']=True
            return 0
        resize(2366,1273)
        from PIL import Image
        from shell_oracle import match_body,match_overlay,proofs
        def primary_ready():
            im=Image.open(capture('primary-wait')).convert('RGB')
            bodies=[p for p in proofs(text()) if p[0]==1]
            if not bodies:return False
            regions=bodies[-1][4];left=min(r[0] for r in regions);top=min(r[1] for r in regions)
            pixels=im.crop((left+16,top+16,left+500,top+80)).tobytes()
            return (len({pixels[i:i+3] for i in range(0,len(pixels),3)})>8
                and 'DERP GET /desktop status=200' in (out/'fixture.log').read_text(errors='replace')
                and match_overlay(im.width,im.height,im.tobytes(),text()))
        wait_for(primary_ready,60,'populated primary before input')
        virtual_screen('virtual-display-before')
        def popup():
            im=Image.open(capture('popup-wait')).convert('RGB')
            return im.getpixel((20,60))==(27,41,60) and im.getpixel((20,450))==(27,41,60)
        def bounds(serial_text):
            bodies=[p for p in proofs(serial_text) if p[0]==1]
            if not bodies:return None
            regions=bodies[-1][4];x=min(r[0] for r in regions);y=min(r[1] for r in regions)
            return [x,y-36,max(r[0]+r[2] for r in regions)-x,max(r[1]+r[3] for r in regions)-y+36]
        # Native title movement exercises the same ShellView DOM path as app
        # chrome, without depending on unrelated lazy app-module readiness.
        initial=bounds(text());assert initial
        title_x=initial[0]+20;title_y=initial[1]+18
        before=len(text());xd('mousemove','--window',window,title_x*a.gtk_scale,(title_y+27)*a.gtk_scale);time.sleep(.1);xd('mousedown','1')
        wait_for(lambda:'kind: 0,' in text()[before:],5,'actual title press')
        actual=re.findall(r'kind: 0, x: (-?\d+), y: (-?\d+), button:',text()[before:])
        result['title_hit']={'expected':[title_x,title_y],'actual':list(map(int,actual[-1])),'gtk_scale':a.gtk_scale}
        assert tuple(map(int,actual[-1]))==(title_x,title_y),'GTK pointer scaling differs from rendered target'
        moves=[]
        for i in range(400):moves.extend(['mousemove --window '+window+f' {(title_x+i%50)*a.gtk_scale} {(title_y+27+i%30)*a.gtk_scale}','sleep 0.006'])
        subprocess.run([str(xdo),'-'],input='\n'.join(moves)+'\n',text=True,env=env,check=True)
        xd('mouseup','1');click_start=time.monotonic();click(136,20)
        save(out/'x11-post-click.json',{'window':window,'geometry':xd('getwindowgeometry','--shell',window),
            'pointer':xd('getmouselocation','--shell'),'display':env['DISPLAY']})
        virtual_screen('virtual-display-post-click')
        # A stable panel click must work after the burst; compare actual popup
        # pixels and native retained proofs, not a completed QMP command.
        responsive=True
        try:wait_for(popup,5,'post-burst physical click')
        except TimeoutError:responsive=False
        result.update(responsive_click=responsive,elapsed=time.monotonic()-click_start,
            physical_reports=text()[before:].count('physical-input'),source_invocation=original['source_invocation'],
            device_queue_full=(out/'qemu-error.log').read_text(errors='replace').count('virtio_input_queue_full'))
        capture('post-burst-final')
        if not a.expect_backlog:
            assert responsive,'click remained behind undelivered motion'
            # Dismiss popup; transient shrink must restore the original frame.
            click(136,20)
            wait_for(lambda:not popup(),20,'launcher closed before resolution change')
            before_bounds=bounds(text());offset=len(text())
            before_image=Image.open(capture('before-resolution')).convert('RGB')
            bx,by,bw,bh=before_bounds
            expected_body=before_image.crop((bx,by+36,bx+bw,by+bh)).tobytes()
            # GTK's minimum is one quarter of its current framebuffer. Enter
            # the small mode through a supported intermediate window size.
            resize(640,480);resize(323,258);resize(2366,1273)
            def restored():
                im=Image.open(capture('restoration-wait')).convert('RGB');tail=text()[offset:]
                overlays=list(proofs(tail,'overlay'))
                return (bounds(tail)==before_bounds and overlays
                    and (0,0,2366,40) in overlays[-1][4]
                    and match_overlay(im.width,im.height,im.tobytes(),tail)
                    and im.crop((bx,by+36,bx+bw,by+bh)).tobytes()==expected_body)
            wait_for(restored,20,'restored geometry and complete rendered content')
            capture('restored-resolution')
            result['restored_bounds']=before_bounds
            result['restored_body_sha256']=hashlib.sha256(expected_body).hexdigest()
        result['qualified']=responsive and not a.expect_backlog
        if a.expect_backlog:assert not responsive,'old code did not reproduce this run'
        q.call('quit');assert vm.wait(timeout=10)==0;result['qmp_quit_ack']=True
        return 0
    finally:
        if q:q.close()
        for child in reversed(children):
            if child.poll() is None:
                child.terminate()
                try:child.wait(timeout=10)
                except subprocess.TimeoutExpired:child.kill();child.wait()
        result['owned_children_stopped']=all(c.poll() is not None for c in children)
        save(out/'result.json',result)
        save(out/'isolation.json',{'net':str(Path('/proc/self/ns/net').readlink()),'parent_net':str(Path(f'/proc/self/fd/{parent_fd}').readlink()),'display':DISPLAY,'wayland':env.get('WAYLAND_DISPLAY'),'xvfb':str(a.tools/'usr/bin/Xvfb')})

if __name__=='__main__':raise SystemExit(main())
