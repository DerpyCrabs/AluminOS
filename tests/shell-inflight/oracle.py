"""Causal adopted-key/mode/ACK evidence and the pinned rendered address glyph."""
import json
from pathlib import Path
import re
FIXTURES=Path(__file__).with_name('fixtures')


def browser_order(serial, token):
    position=0
    for marker in (f'Shell input adopted view=3 token={token} ', 'output-mode width=640 height=480 ',
                   f'Shell input completed view=3 token={token} status=0', 'Shell viewport view=3 width=640 height=404'):
        boundary='' if marker.endswith(' ') else r'(?=\r?\n|$)'
        found=re.search(re.escape(marker)+boundary,serial[position:])
        if found is None:return False
        position+=found.end()
    return len(re.findall(rf'Shell input completed view=3 token={token} status=\d+(?=\r?\n|$)',serial))==1


def retry(serial,view,width,height):
    marker=f'Shell resize-busy view={view} width={width} height={height}'
    busy=re.search(re.escape(marker)+r'(?=\r?\n|$)',serial)
    if busy is None:return None
    position=busy.start()
    adopted=re.findall(rf'Shell input adopted view={view} token=(\d+) key=\d+ label=(\d+) down=([01])',serial[:position])
    if not adopted:return None
    token,label,down=adopted[-1]
    if re.search(rf'Shell input completed view={view} token={token} ',serial[:position]):return None
    if len(re.findall(rf'Shell input completed view={view} token={token} status=\d+(?=\r?\n|$)',serial))!=1:return None
    completed=re.search(rf'Shell input completed view={view} token={token} status=0(?=\r?\n|$)',serial[position:])
    if completed is None:return None
    accepted=f'Shell viewport view={view} width={width} height={height}'
    if re.search(re.escape(accepted)+r'(?=\r?\n|$)',serial[position+completed.end():]) is None:return None
    return {'view':view,'token':int(token),'label':int(label),'down':int(down),'width':width,'height':height}


def address_a(frame,target="aarch64"):
    width,height,pixels=frame
    if target not in ('aarch64','x86_64'):raise ValueError('closed glyph target required')
    name='address-a-x86' if target=='x86_64' else 'address-a'
    spec=json.loads((FIXTURES/(name+'.json')).read_text())
    x,y,w,h=(spec[key] for key in ('x','y','width','height'))
    if len(pixels)!=width*height*3 or x+w>width or y+h>height:return False
    expected=(FIXTURES/(name+'.rgb8')).read_bytes()
    if len(expected)!=w*h*3:raise ValueError('invalid consumed glyph fixture')
    actual=b''.join(pixels[((y+row)*width+x)*3:((y+row)*width+x+w)*3] for row in range(h))
    return actual==expected
