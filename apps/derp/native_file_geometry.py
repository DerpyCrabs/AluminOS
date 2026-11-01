"""Closed availability9c5 native-files chrome geometry, not a generic palette scan.

Extends the working shell-replay content oracle's latest body/overlay ownership
checks with authenticated default-dark focused chrome and complete visible title
and resize geometry. The historical blue desktop-UX oracle remains unchanged.
"""
import hashlib,json,re
from pathlib import Path
UI_MANIFEST='9c5fdb27510dd2d162d7cbe40389a7012147d1f8270a4362012706d3ab9745c4'
SOURCES={
 'ui/shell-web/src/main.tsx':'5d717f88c2ff9795b7e451dcc502eea4d900b51612bf84f7c47c72608f906674',
 'ui/shell-web/src/model.ts':'cdaacd0a2ea21124c8d6ea06f6849f0c2a6ce454459152e57b04fca690c74fc7',
 'ui/shell-web/src/style.css':'a3707e15a88c5a00b6af93f21d97b048a9215fa2651fb92aa5c553ac7f45d1dc',
 'ui/shell-web/src/theme.ts':'b14b16b065cc4a6e958448791cc8a897b18893b015b88aeed963a5fce0a14b82',
 'ui/shell-web/src/themes.css':'24f0a9bd110787d78b8a97058d49e0c3e81d82916cf04513524899c2711c2eae',
}
ASSETS={
 'assets/index-CJj6dyFW.js':'432a5a2b43910022346f1d6c12f3ae8f18cc38f758330d40ea02f998e0fa5f33',
 'assets/index-DPUOOXQ4.css':'08bc0007d5e03a2020f11f0be966f70557016b12a0db67f75676621000b3ccb6',
 'index.html':'2ec422aec8773468aef90a2963b33f70bd9228b040c7acac7404301b42807dc7',
}
BODY=(48,124,720,484) # Frozen1024 profile: primary32,72,960,640; app +16,16,min720/520; title36.
TITLE=(48,88,720,36);HANDLE=(756,596,12,12)
BODY_REGIONS=[(48,124,720,472),(48,596,708,12)]
_LAUNCH=re.compile(r'\bderp-native launch view=([1-9]\d*) status=0 producer=1 app=([1-9]\d*) reopen=(?:true|false)(?=\s|$)')
def require(value,message):
 if not value:raise ValueError(message)
def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def regular(path):
 path=Path(path).absolute();require(path.resolve()==path and path.is_file()and not path.is_symlink(),'regular canonical profile input required');return path

def authenticate(assets,manifest,source):
 """Bind the selected UI bytes and geometry's actual source declarations."""
 manifest=regular(manifest);require(digest(manifest)==UI_MANIFEST,'closed availability UI manifest required');record=json.loads(manifest.read_text());assets=Path(assets).absolute();source=Path(source).absolute()
 require(assets.resolve()==assets and source.resolve()==source,'canonical profile roots required');require(record['assets']==ASSETS,'closed UI asset set differs')
 paths=list(assets.rglob('*'));require(not any(path.is_symlink()for path in paths),'profile asset symlink');require({p.relative_to(assets).as_posix()for p in paths if p.is_file()}==set(ASSETS),'profile asset exact set differs')
 for name,pin in ASSETS.items():require(digest(regular(assets/name))==pin,'profile asset hash differs')
 for name,pin in SOURCES.items():require(record['source']['files'].get(name)==pin and digest(regular(source/name))==pin,'profile geometry source differs')
 return Geometry(UI_MANIFEST)

def background(frame,body):
 x,y,w,h=body;pixels=frame[2];width=frame[0]
 return bytes(value for px,py in [(x+4,y+4),(x+w-5,y+4),(x+4,y+h-5),(x+w-5,y+h-5)]for value in pixels[(int(py)*width+int(px))*3:(int(py)*width+int(px))*3+3])

def body_matches(frame,source,count,nonuniform,regions,shell):
 # Ownership still requires the exact native source/scanout fingerprint. The
 # 8x8 grid can miss sparse text; inspect only this closed profile's body,
 # never its title, resize handle or desktop. This is not a text-content test.
 width,height,pixels=frame
 if len(pixels)!=width*height*3 or count<64:return False
 try:
  if shell.fingerprint(pixels,width,height,regions)!=(source,count):return False
 except ValueError:return False
 if (width,height)!=(1024,768)or regions!=BODY_REGIONS or count!=128:return nonuniform
 x,y,_,_=regions[0];color=pixels[(y*width+x)*3:(y*width+x)*3+3]
 for x,y,w,h in regions:
  uniform=color*w
  for row in range(y,y+h):
   if pixels[(row*width+x)*3:(row*width+x+w)*3]!=uniform:return True
 return False

def _title_signature(frame,rect,active):
 x,y,w,h=rect
 if min(x,y)<0 or w<240 or h!=36 or x+w>frame[0]or y+h>frame[1]:return False
 width,_,pixels=frame
 def rgb(px,py):return tuple(pixels[(py*width+px)*3:(py*width+px)*3+3])
 # Inactive border #ffffff2e composited over card#28 is #4f.
 primary,ring,foreground=((233,233,233),(134,134,134),(24,24,24))if active else((40,40,40),(79,79,79),(183,183,183))
 if any(rgb(px,py)!=ring for px,py in [*((px,y)for px in range(x,x+w)),*((px,y+h-1)for px in range(x,x+w)),*((x,py)for py in range(y+1,y+h-1)),*((x+w-1,py)for py in range(y+1,y+h-1))]):return False
 colors=[rgb(px,py)for py in range(y+1,y+h-1)for px in range(x+1,x+w-1)]
 # Focused primary#e9e9e9 and real text/icons#181818, not an arbitrary gray box.
 return colors.count(primary)*4>=len(colors)*3 and colors.count(foreground)>=32

FOCUS_POINT=(408,106)
SELECTION_PARK=(408,142)
SELECTION_SOURCES={
 'src/features/explorer/FileBrowserSurface.tsx':'b621ea52346685d20351bc3ac7f75ff130208a319587efb00ef471e7dfdfd926',
 'src/features/explorer/FileBrowserPane.tsx':'5ccf0445299b16aa6012aa9aa1ebfd45905b39bee9c388ce9881c810720f2533',
 'src/features/explorer/file-selection.ts':'d2b639995f4e29e3a3fb49fd7cb6d28f725e403f8a1ed7ba9e455c908883ac8c',
 'src/features/explorer/Breadcrumbs.tsx':'2e6b474b8e88e2f88faec7fa40d2bc931f9589cabe09209943e5866ec0127dc2',
 'src/globals.css':'7cbd5c50817afa7bce78767b07cf63be9e32f54cc421d6081cc3db073252cd01',
}
def authenticate_selection(frontend,source):
 # The authenticated real build receipt binds the style source to served66.
 source=Path(source);frontend=Path(frontend);audit=regular(source/'postbuild-source-audit.json');provenance=regular(source/'frontend-compatibility-provenance.json')
 require(digest(audit)=='fea5891116a94915482d560521e5295f040537e8ad85e55fb6fe176631dba8fc'and digest(provenance)=='9d4f0fca8d133906bcb9f52fc1f2d8a6d7c098d94b7a6d6ebd69c8547421400e','closed fresh66 selection build proof differs');record=json.loads(audit.read_text());require(record['provenance_sha256']==digest(provenance),'selection build/source association differs')
 for name,pin in SELECTION_SOURCES.items():require(record['fresh_sources'].get(name)==pin and digest(regular(source/'source'/name))==pin,'selection source differs')
 for name,pin in {'assets/index-Dw_jPApg.js':'fad0a97cfc6ce13a43be44738ca44099ed2a28d169b8942461e702fa5a1bcc9e','assets/index-Nb3VOU2U.css':'02a368187356062f782196203c4f25e07b3f17ad3ea303c24f220f1c4d96fa55'}.items():require(digest(regular(frontend/name))==pin and json.loads(provenance.read_text())['assets']['dist/client/'+name]==pin,'selection compiled asset differs')
 return True
def safe_library_focus_point(point):
 require(isinstance(point,(tuple,list))and len(point)==2 and all(type(v)is int for v in point)and tuple(point)==FOCUS_POINT,'only the closed safe Library title interior may be clicked')
 x,y,w,h=TITLE;require(x+44<=point[0]<x+w-96 and y+4<=point[1]<y+h-4,'focus point overlaps title controls/body');return tuple(point)

class Geometry:
 def __init__(self,profile):require(profile==UI_MANIFEST,'closed availability geometry profile required');self.profile=profile
 def _owned(self,frame,serial,view,shell,receipt):
  require(self.profile==UI_MANIFEST and frame[:2]==(1024,768)and len(frame[2])==1024*768*3,'closed availability profile/scanout differs')
  require(type(view)is int and view>=3,'native app identity required');launches=[m for m in _LAUNCH.finditer(serial)if int(m[1])==view]
  require(len(launches)==1 and not re.search(rf'\b(?:derp-native closed|Shell retirement cancel) view={view}(?=\s|$)',serial),'native app missing/ambiguous/closing/closed')
  bodies=[m for m in shell.PATTERN.finditer(serial)if m[1]=='body'and int(m[2])==view];require(bodies,'native target body missing');target=bodies[-1];require(target.start()>launches[0].end(),'target body predates native admission');proof=shell.proofs(target[0])[0];_,source,count,nonuniform,regions=proof
  require(regions==BODY_REGIONS and body_matches(frame,source,count,nonuniform,regions,shell),'current complete target body differs')
  # Proofs are retained per view. Reject a newer live owner at this same body,
  # rather than lending an older identical Library raster to the wrong view.
  admitted=[int(m[1])for m in _LAUNCH.finditer(serial)]
  for match in shell.PATTERN.finditer(serial):
   other=int(match[2])
   if match[1]!='body'or other<3 or other==view or match.start()<=target.start():continue
   if admitted.count(other)==1 and receipt.retired(serial,other):continue
   other_regions=shell.proofs(match[0])[0][4]
   require(other_regions!=BODY_REGIONS,'another live native view owns this retained body')
  require(receipt.popup_ready(frame,serial,None,0,shell),'latest shell ownership/overlay differs or popup occludes native chrome');overlay=receipt._latest_overlay(frame,serial,shell);require(overlay is not None,'latest overlay missing');visible=overlay[1]
  batches=list(re.finditer(r'\bshell-regions count=(\d+)(?=\r?\n|$)',serial));require(batches,'native chrome interactive ownership missing');batch=batches[-1];interactive=[tuple(map(int,m.groups()))for m in re.finditer(r'\bshell-region x=(-?\d+) y=(-?\d+) width=(\d+) height=(\d+)(?=\r?\n|$)',serial[batch.end():])]
  require(len(interactive)==int(batch[1])and len(interactive)==len(set(interactive))and sorted(interactive)==sorted(visible),'interactive/visible chrome ownership differs')
  require(visible.count(TITLE)==visible.count(HANDLE)==1,'complete visible native title/resize required')
  x,y,w,h=HANDLE;pixels=frame[2];colors=[tuple(pixels[(py*1024+px)*3:(py*1024+px)*3+3])for py in range(y,y+h)for px in range(x,x+w)]
  require(colors.count((56,56,56))>=50 and colors.count((137,164,197))>=8,'current native resize chrome differs')
  return visible
 def body(self,frame,serial,view,shell,receipt):
  visible=self._owned(frame,serial,view,shell,receipt);focused=[tuple(r)for r in visible if r[3]==36 and _title_signature(frame,r,True)];require(focused==[TITLE],'focused native chrome missing/ambiguous/wrong theme');return BODY
 def inactive_library_focus_point(self,frame,serial,view,shell,receipt,baseline):
  # This admits ONE planned focus operation, never normal-row/editor input.
  require(view==3,'only the first Library pre-focus transition is admitted');visible=self._owned(frame,serial,view,shell,receipt)
  require(_title_signature(frame,TITLE,False)and not any(_title_signature(frame,r,True)for r in visible if r[3]==36),'exact inactive Library chrome required; duplicate focus forbidden')
  require(background(frame,BODY)==baseline,'pre-focus Library backdrop differs'); # No file-row measurement while unfocused.
  return safe_library_focus_point(FOCUS_POINT)
 def normal(self,frame,serial,view,shell,receipt,baseline,count,rows):
  try:
   body=self.body(frame,serial,view,shell,receipt)
   return type(count)is int and count>0 and background(frame,body)==baseline and len(rows(frame,body))==count
  except ValueError:return False
 def selection_park_point(self,frame,serial,view,shell,receipt,baseline,names,rows):
  require(self.normal(frame,serial,view,shell,receipt,baseline,len(names),rows),'current normal Library required before planned park')
  # Home/CopyTarget breadcrumbs end left of this gap; action icons start580.
  # This toolbar has no pointer-enter selection handler in pinned Surface/Pane.
  width,_,pixels=frame;require(all(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])==(38,38,38)for y in range(136,149)for x in range(396,421)),'owned blank toolbar park is occluded/control/nonblank');return SELECTION_PARK
 def selected(self,frame,serial,view,shell,receipt,baseline,names,index,rows):
  if type(index)is not int or not 0<=index<len(names)or len(names)!=len(set(names))or not self.normal(frame,serial,view,shell,receipt,baseline,len(names),rows):return False
  centers=rows(frame,BODY);width,_,pixels=frame;selected=[]
  # Source bg-accent oklch(.36 0 0) -> sRGB61; hover muted/50 is NOT selection.
  for row,center in enumerate(centers):
   center=round(center);colors=[tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])for y in range(center-7,center+8)for x in range(308,568)]
   if colors.count((61,61,61))*100>=len(colors)*98:selected.append(row)
  return selected==[index]
