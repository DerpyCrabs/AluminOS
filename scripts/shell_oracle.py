"""Palette-independent comparison of retained browser pixels with real scanout."""
import ast
import re
PATTERN=re.compile(r'shell-(body|overlay) view=(\d+) source=([0-9a-f]{16}) output=([0-9a-f]{16}) samples=(\d+) nonuniform=(true|false) regions=(\[.*\])')
def fingerprint(pixels,width,height,regions):
 value=0xcbf29ce484222325;count=0
 def add(data):
  nonlocal value
  for byte in data:value=((value^byte)*0x100000001b3)&((1<<64)-1)
 for x,y,w,h in regions:
  if min(x,y)<0 or min(w,h)<=0 or x+w>width or y+h>height:raise ValueError('proof region outside scanout')
  for sy in range(8):
   for sx in range(8):
    px=x+sx*w//8;py=y+sy*h//8;offset=(py*width+px)*3
    add(px.to_bytes(4,'little'));add(py.to_bytes(4,'little'));add(pixels[offset:offset+3]);count+=1
 return value,count
def proofs(serial,kind="body"):
 result=[]
 for line in serial.splitlines():
  match=PATTERN.search(line)
  if not match:continue
  record_kind,view,source,output,count,nonuniform,regions=match.groups()
  if record_kind!=kind:continue
  source=int(source,16);output=int(output,16);regions=ast.literal_eval(regions)
  if source!=output:raise ValueError('native source/composition pixels differ')
  result.append((int(view),source,int(count),nonuniform=='true',regions))
 return result
def match_body(width,height,pixels,serial,view=1):
 if len(pixels)!=width*height*3:raise ValueError('incomplete scanout')
 for identity,source,count,nonuniform,regions in reversed(proofs(serial)):
  if identity!=view or not nonuniform or count<64:continue
  try:actual,samples=fingerprint(pixels,width,height,regions)
  except ValueError:continue
  if actual==source and samples==count:return True
 return False

def match_overlay(width,height,pixels,serial,popup=False):
 if len(pixels)!=width*height*3:raise ValueError('incomplete scanout')
 for identity,source,count,nonuniform,regions in reversed(proofs(serial,"overlay")):
  if identity!=2 or not nonuniform or count<64:continue
  if popup and not any(40<=y<100 and h>80 and w>200 for x,y,w,h in regions):continue
  try:actual,samples=fingerprint(pixels,width,height,regions)
  except ValueError:continue
  if actual==source and samples==count:return True
 return False


def retired(serial,view):
 """Require ordered engine finalization, owner FIFO drain and native removal."""
 markers=(f'Shell retirement collected view={view}',f'Shell retirement barrier view={view}',
          f'derp-native closed view={view} result=Ok(())')
 position=0
 for marker in markers:
  match=re.search(re.escape(marker)+r'(?:\r?\n|$)',serial[position:])
  if match is None:return False
  position+=match.end()
 return True
