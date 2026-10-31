"""Plain-browser mode proof: current document, true viewport and retained pixels."""
import importlib.util,re,sys
from pathlib import Path
sys.dont_write_bytecode=True
ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
shell=load('shell_mode_pixels',ROOT/'scripts/shell_oracle.py')
nav=load('shell_mode_document',ROOT/'tests/shell-navigation/oracle.py')

def content(serial,frame,view,overlay_serial=None):
    width,height,pixels=frame
    if len(pixels)!=width*height*3:raise ValueError('incomplete scanout')
    bodies=[p for p in shell.proofs(serial) if p[0]==view]
    overlays=[p for p in shell.proofs(overlay_serial if overlay_serial is not None else serial,'overlay') if p[0]==2]
    if not bodies or not overlays:raise ValueError('missing body or overlay proof')
    for proof in (bodies[-1],overlays[-1]):
        _,source,count,nonuniform,regions=proof
        if not nonuniform or count<64 or shell.fingerprint(pixels,width,height,regions)!=(source,count):raise ValueError('latest retained proof differs from scanout')
    regions=bodies[-1][4]
    x=min(r[0] for r in regions);y=min(r[1] for r in regions)
    right=max(r[0]+r[2] for r in regions);bottom=max(r[1]+r[3] for r in regions)
    titles=[r for r in overlays[-1][4] if r[0]==x and r[2]==right-x and r[3]==36 and r[1]+36==y]
    if not titles or any(r[1]<40 for r in titles):raise ValueError('title is hidden under panel')
    return [x,y,right-x,bottom-y]

def frame(before,after,raster,width,height,view=3):
    current=nav.current(before,view)
    if not current or not current[1] or current[2]!='https://aluminos.test/shell-input' or nav.current(before+after,view)!=current:raise ValueError('current browser document changed or was not ready')
    mode=re.search(rf'output-mode width={width} height={height} viewport=\d+x\d+(?=\s|$)',after)
    if mode is None or raster[:2]!=(width,height):raise ValueError('missing fresh mode acknowledgement or scanout size')
    fresh=after[mode.end():]
    bounds=content(before+after,raster,view,fresh)
    overlay=shell.proofs(fresh,'overlay')[-1]
    if (0,0,width,40) not in overlay[4]:raise ValueError('panel did not cover the resized output')
    sizes=re.findall(rf'Shell viewport view={view} width=(\d+) height=(\d+)(?=\s|$)',fresh)
    shell_sizes=re.findall(r'Shell viewport view=2 width=(\d+) height=(\d+)(?=\s|$)',fresh)
    if not sizes or tuple(map(int,sizes[-1]))!=tuple(bounds[2:]):raise ValueError('actual Page viewport differs from native content')
    if not shell_sizes or tuple(map(int,shell_sizes[-1]))!=(width,height):raise ValueError('shell Page viewport differs from output')
    # Fixed-right CSS marker proves actual responsive layout, independently of
    # padded backing allocation or a clipped older image.
    x,y,w,h=bounds;offset=((y+24)*width+x+w-40)*3
    if tuple(raster[2][offset:offset+3])!=(100,160,60):raise ValueError('responsive browser marker missing')
    bottom=((y+h-24)*width+x+w-40)*3
    if tuple(raster[2][bottom:bottom+3])!=(255,0,0):raise ValueError('responsive browser height marker missing')
    return {'view':view,'content':bounds,'viewport':list(map(int,sizes[-1])),'body_and_overlay_equal':True}
