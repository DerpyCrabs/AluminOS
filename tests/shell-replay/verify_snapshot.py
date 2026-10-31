"""Replay actual copied-frame red/green captures with retained source equality."""
import sys
sys.dont_write_bytecode=True
import hashlib,json
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'scripts'))
from shell_oracle import match_body,match_overlay

def frame(path):
    header=path.read_bytes().split(b'\n',3)
    if len(header)!=4 or header[0]!=b'P6' or header[2]!=b'255':raise ValueError('RGB PPM required')
    width,height=map(int,header[1].split())
    if len(header[3])!=width*height*3:raise ValueError('incomplete raster')
    return width,height,header[3]

def verify(red,green,before,after):
    old=(red/'serial.log').read_text();new=(green/'serial.log').read_text()
    old_frames=list(red.glob('panel-*.ppm'))
    assert old_frames and not any(match_overlay(*frame(p),old) for p in old_frames)
    assert any(match_body(*frame(p),old,view=1) for p in old_frames)
    selected=next((p for p in green.glob('launcher-*.ppm') if match_body(*frame(p),new,view=1) and match_overlay(*frame(p),new,popup=True)),None)
    assert selected is not None,'populated primary and physical shell popup must coexist'
    width,height,pixels=frame(selected)
    assert not match_overlay(width,height,bytes([255])*(width*height*3),new,popup=True)
    assert not match_overlay(width,height,pixels,new.replace('shell-overlay view=2','shell-overlay view=99'),popup=True)
    a=json.loads(before.read_text())['files'];b=json.loads(after.read_text())['files']
    delta=[k for k in sorted(set(a)|set(b)) if a.get(k)!=b.get(k)]
    assert delta==['kernel/src/browser_services.rs'],delta
    return {'scope':'copied-frame rendering and physical launcher only','capture':str(selected),'sha256':hashlib.sha256(selected.read_bytes()).hexdigest(),'source_delta':delta,'primary_body_and_popup_equal':True,'white_and_wrong_view_rejected':True,'full_input_navigation_close_modes':False}

if __name__=='__main__':
    if len(sys.argv)!=5:raise SystemExit('RED_CAPTURE_DIR GREEN_CAPTURE_DIR BEFORE_SOURCE_MANIFEST AFTER_SOURCE_MANIFEST')
    print(json.dumps(verify(*(Path(arg) for arg in sys.argv[1:])),indent=2))
