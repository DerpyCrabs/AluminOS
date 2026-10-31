"""Combined output-mode evidence. Monitor geometry alone never qualifies a mode."""
import importlib.util
import re
import sys
sys.dont_write_bytecode=True
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path)
    module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
shell=load('combined_mode_shell',ROOT/'scripts/shell_oracle.py')
player=load('combined_mode_player',Path(__file__).with_name('ended_player.py'))
def parse(data):
    # QMP screendump emits exactly this binary P6 header. Preserve whitespace
    # pixel bytes: consume only the three header newlines, never strip raster.
    parts=data.split(b'\n',3)
    if len(parts)!=4 or parts[0]!=b'P6' or parts[2]!=b'255':raise ValueError('expected QMP RGB8 P6')
    dimensions=parts[1].split()
    if len(dimensions)!=2 or any(not value.isdigit() for value in dimensions):raise ValueError('invalid QMP dimensions')
    width,height=map(int,dimensions)
    if not (0<width<=8192 and 0<height<=8192) or len(parts[3])!=width*height*3:raise ValueError('incomplete/bounded QMP raster')
    return width,height,parts[3]

def frame(serial_before,serial_after,data,width,height,view):
    if view<3:raise ValueError('independent native app view required')
    if re.search(rf'derp-native ready view={view}(?=\s|$)',serial_before) is None:
        raise ValueError('app was not ready before output request')
    marker=rf'output-mode width={width} height={height} viewport=\d+x\d+(?=\s|$)'
    acknowledged=re.search(marker,serial_after)
    if acknowledged is None:raise ValueError('no new guest output-mode acknowledgement')
    fresh=serial_after[acknowledged.end():]
    w,h,pixels=parse(data)
    if (w,h)!=(width,height):raise ValueError('actual QMP scanout dimensions differ')
    # Unchanged retained content does not emit another body hash on output
    # growth. Its LATEST native proof must still match the fresh QMP pixels;
    # never search older matching content after a newer publication.
    bodies=[record for record in shell.proofs(serial_before+serial_after) if record[0]==view]
    if not bodies:raise ValueError('no native app source/output proof')
    latest=bodies[-1]
    overlay=None
    for proof in reversed(shell.proofs(fresh,'overlay')):
        identity,source,count,nonuniform,regions=proof
        if identity!=2 or not nonuniform:continue
        actual,samples=shell.fingerprint(pixels,w,h,regions)
        if actual==source and samples==count:overlay=proof;break
    if overlay is None:raise ValueError('no fresh shell source/output pixel match')
    # Backing stores may be padded or retained across a viewport change. Only
    # the public Page observation after native resize attests engine geometry.
    viewports=re.findall(rf'\bShell viewport view={view} width=(\d+) height=(\d+)(?=\s|$)',fresh)
    if not viewports:raise ValueError('no fresh actual Page viewport observation')
    viewport=tuple(map(int,viewports[-1]))
    for identity,source,count,nonuniform,regions in [latest]:
        if identity!=view or not nonuniform:continue
        actual,samples=shell.fingerprint(pixels,w,h,regions)
        if actual!=source or samples!=count:continue
        # The focused app is obscured only by its measured chrome corner.
        # Bounding all proof strips recovers the complete native content rect.
        left=min(x for x,y,rw,rh in regions);top=min(y for x,y,rw,rh in regions)
        right=max(x+rw for x,y,rw,rh in regions);bottom=max(y+rh for x,y,rw,rh in regions)
        # The native36px title rectangle recovers content hidden by the40px
        # top panel when a shrunken window is moved to y=0. Visible pixels alone
        # would incorrectly infer height440 rather than native444 at640x480.
        titles=[(x,y,rw,rh) for x,y,rw,rh in overlay[4] if x==left and rw==right-left and rh==36 and y+36<=top<=max(y+36,40)]
        if not titles:raise ValueError('no measured title/content geometry')
        title=max(titles,key=lambda rect:rect[1]);expected=(right-left,bottom-(title[1]+36))
        if expected!=viewport:
            raise ValueError(f'app viewport {viewport} differs from measured native content {expected}')
        return {'width':w,'height':h,'view':view,'viewport':list(viewport),'content':[left,title[1]+36,*expected],'body_samples':count,'body_proof':'post-mode' if latest in shell.proofs(fresh) else 'retained'}
    raise ValueError('no matched native app proof')

def progress(serial_before,serial_after,view):
    if re.search(rf'derp-native launch view={view} status=0 producer=1 app=\d+ reopen=false(?=\s|$)',serial_before) is None:
        raise ValueError('missing exact independent app launch identity')
    if re.search(rf'derp-native (?:closed|launch) view={view}(?=\s|$)',serial_after):
        raise ValueError('app replaced during mode sequence')
    media_view=view+1
    launch=re.search(rf'derp-native launch view={media_view} status=0 producer=1 app=\d+ reopen=false(?=\s|$)',serial_after)
    ready=re.search(rf'derp-native ready view={media_view}(?=\s|$)',serial_after)
    if launch is None or ready is None or launch.end()>ready.start():raise ValueError('no fresh native media view after modes')
    # Subsequent real physical input must produce complete native media progress;
    # a QMP acknowledgement or native input report alone cannot satisfy this.
    physical=re.search(r'physical-input ',serial_after)
    if physical is None or physical.end()>launch.start():raise ValueError('no physical input before new native media view')
    begin=re.search(r'AUDIO-CONSUMER begin worker=(\d+) rate=48000 channels=2(?=\s|$)',serial_after)
    end=re.search(r'AUDIO-CONSUMER end frames=(\d+) completed=(\d+) nonzero=(\d+)(?=\s|$)',serial_after)
    if not begin or not end or ready.end()>begin.start() or begin.end()>end.start() or int(begin[1])==0:
        raise ValueError('no ordered subsequent real native PCM cycle')
    frames,completed,nonzero=map(int,end.groups())
    if not (192000<=frames<=193440 and frames==completed and frames%480==0 and nonzero==383360):
        raise ValueError('incomplete real decoded media extent')
    return {'worker':int(begin[1]),'frames':frames,'completed':completed,'nonzero':nonzero}

def host_requests(requests):
    position=0
    for marker in ('DERP POST /api/desktop/resolve status=200','DERP GET /api/audio/metadata/arm-tone.wav status=200','DERP GET /api/media/arm-tone.wav status=200'):
        matched=re.search(re.escape(marker)+r'(?=\s|$)',requests[position:])
        if matched is None:raise ValueError('missing ordered real host request: '+marker)
        position+=matched.end()

def backend_fixture(document):
    expected=[('Favorites',True,'folder'),('Most Played',True,'folder'),
              ('arm-colors.png',False,'image'),('arm-motion.mp4',False,'video'),
              ('arm-notes.txt',False,'text'),('arm-tone.wav',False,'audio')]
    files=document.get('files') if isinstance(document,dict) else None
    if not isinstance(files,list) or any(not isinstance(row,dict) for row in files):
        raise ValueError('expected owned host fixture listing')
    if [(row.get('path'),row.get('isDirectory'),row.get('type')) for row in files]!=expected:
        raise ValueError('exact four-file fixture plus two virtual rows required')
    if any(type(row.get('size')) is not int or row['size']<=0 for row in files[2:]):
        raise ValueError('empty or invalid fixture media')

def media_frame(serial,data,view):
    width,height,pixels=parse(data)
    bodies=[proof for proof in shell.proofs(serial) if proof[0]==view]
    if not bodies or not bodies[-1][3] or bodies[-1][2]<64 or not bodies[-1][4]:
        raise ValueError('no latest sampled native media body')
    _,source,count,_,regions=bodies[-1]
    if shell.fingerprint(pixels,width,height,regions)!=(source,count):
        raise ValueError('latest native media body differs from actual scanout')
    overlays=[proof for proof in shell.proofs(serial,'overlay') if proof[0]==2]
    if not overlays or not overlays[-1][3] or overlays[-1][2]<64 or not overlays[-1][4]:
        raise ValueError('no latest nonempty native media overlay')
    _,overlay_source,overlay_count,_,overlay_regions=overlays[-1]
    if shell.fingerprint(pixels,width,height,overlay_regions)!=(overlay_source,overlay_count):
        raise ValueError('latest media overlay differs from actual scanout')
    viewports=re.findall(rf'\bShell viewport view={view} width=(\d+) height=(\d+)(?=\s|$)',serial)
    if not viewports:raise ValueError('no actual media Page viewport')
    viewport=tuple(map(int,viewports[-1]))
    left=min(x for x,y,w,h in regions);top=min(y for x,y,w,h in regions)
    right=max(x+w for x,y,w,h in regions);bottom=max(y+h for x,y,w,h in regions)
    if (right-left,bottom-top)!=viewport:raise ValueError('complete measured media content differs from Page viewport')
    content=[left,top,*viewport]
    rendered=player.qualify((width,height,pixels),content)
    return {'view':view,'body_samples':count,'overlay_samples':overlay_count,'content':content,'viewport':list(viewport),'rendered':rendered,'ended':True}

def capture_partition(record,next_start,total):
    start,end=record['serial_offset'],record['serial_checked_end']
    if any(type(o) is not int for o in (start,end,next_start,total)) or not 0<=start<end<=next_start<=total:
        raise ValueError('invalid exact checked-capture serial partition')
    return start,end

def quit_acknowledged(packets):
    quits=[p['host-command'] for p in packets if p.get('host-command',{}).get('execute')=='quit']
    if len(quits)!=1:raise ValueError('exactly one owned QMP quit required')
    identity=quits[0]['id']
    request_index=next(i for i,p in enumerate(packets) if p.get('host-command') is quits[0])
    replies=[p for p in packets if p.get('id')==identity]
    if len(replies)!=1 or 'return' not in replies[0] or 'error' in replies[0] or packets.index(replies[0])<=request_index:raise ValueError('missing actual quit acknowledgement')
    if any(p.get('event')=='STOP' for p in packets) or sum(p.get('event')=='RESUME' for p in packets)!=1:
        raise ValueError('unexpected pause/resume during mode verification')
    shutdowns=[p for p in packets if p.get('event')=='SHUTDOWN']
    if len(shutdowns)!=1 or shutdowns[0].get('data',{}).get('reason')!='host-qmp-quit' or packets.index(shutdowns[0])<=request_index:raise ValueError('missing clean owned QMP shutdown')

def qualify(directory):
    import json
    directory=Path(directory)
    result=json.loads((directory/'result.json').read_text())
    records=result['modes']
    if [(r['width'],r['height']) for r in records]!=[(800,600),(1280,720),(640,480),(1024,768)]:raise ValueError('four ordered real modes required')
    serial=(directory/'serial.log').read_text()
    offsets=[r['serial_offset'] for r in records]+[result['post_mode_serial_offset']]
    if any(not isinstance(o,int) or not 0<=o<=len(serial) for o in offsets) or offsets!=sorted(set(offsets)):raise ValueError('invalid mode evidence partition')
    view=result['view']
    checked=[]
    for index,record in enumerate(records):
        path=Path(record['capture'])
        if path.is_absolute() or '..' in path.parts or (directory/path).is_symlink():raise ValueError('capture escapes owned output')
        start,end=capture_partition(record,offsets[index+1],len(serial))
        checked.append(frame(serial[:start],serial[start:end],(directory/path).read_bytes(),record['width'],record['height'],view))
    pcm=progress(serial[:offsets[0]],serial[offsets[-1]:],view)
    host_requests((directory/'https/requests.log').read_text())
    quit_acknowledged([json.loads(line) for line in (directory/'qmp.jsonl').read_text().splitlines()])
    if result['qemu_exit']!=0:raise ValueError('QEMU did not exit cleanly')
    final_end=result['final_serial_checked_end']
    if type(final_end) is not int or not offsets[-1]<final_end<=len(serial):raise ValueError('invalid final capture partition')
    rendered=media_frame(serial[:final_end],(directory/'final.ppm').read_bytes(),view+1)
    audio=load('mode_wave_oracle',Path(__file__).with_name('audio_oracle.py'))
    worker,ends=audio.native_cycles(serial,1)
    if worker!=pcm['worker'] or ends[0]!=(pcm['frames'],pcm['completed'],pcm['nonzero']):raise ValueError('extra/changed PCM cycle')
    waveform=audio.check_wave(directory/'audio.wav')
    return {'modes':checked,'pcm':pcm,'waveform':waveform,'rendered_media':rendered,'video_acceptance':False,'full_case_acceptance':False}

if __name__=='__main__':
    import argparse,json
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('directory',type=Path);args=parser.parse_args()
    print(json.dumps(qualify(args.directory),indent=2))
