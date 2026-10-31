"""Bounded rendered-player references for two measured, unmodified frontend layouts.

These small glyph/icon/thumb crops are byte-identical in actual wide and reflowed
captures. Coordinates are measured per layout, never scaled from the old frame.
A full native source/scanout proof and real PCM/WAV are separate required gates.
"""
import hashlib
import json
from pathlib import Path
FIXTURES=Path(__file__).with_name('fixtures')
CATALOG=json.loads((FIXTURES/'ended-player.json').read_text())
RGB=(FIXTURES/'ended-player.rgb8').read_bytes()
if len(RGB)!=CATALOG['rgb8_bytes'] or hashlib.sha256(RGB).hexdigest()!=CATALOG['rgb8_sha256']:
    raise ValueError('rendered Ended fixture bytes changed')

def qualify(frame,content):
    width,height,pixels=frame
    left,top,w,h=content
    if len(pixels)!=width*height*3 or min(left,top)<0 or min(w,h)<=0 or left+w>width or top+h>height:
        raise ValueError('complete visible media content required')
    layout=next((record for record in CATALOG['layouts'] if record['viewport']==[w,h]),None)
    if layout is None:raise ValueError('unqualified media player layout')
    for region in layout['regions']:
        x,y,rw,rh=region['rect'];offset=region['offset'];size=region['bytes']
        expected=RGB[offset:offset+size]
        if len(expected)!=rw*rh*3 or hashlib.sha256(expected).hexdigest()!=region['sha256']:
            raise ValueError('rendered Ended fixture region changed')
        actual=b''.join(pixels[((top+y+row)*width+left+x)*3:((top+y+row)*width+left+x+rw)*3] for row in range(rh))
        if actual!=expected:raise ValueError('rendered completed player differs: '+region['name'])
    return {'layout':layout['layout'],'elapsed':'0:04','duration':'0:04','controls':'play+completed-seek','reference_rgb8_sha256':CATALOG['rgb8_sha256']}
