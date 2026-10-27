#!/usr/bin/env python3
"""Finite diagnostic scanout barriers, never a browser acceptance classifier."""
import sys
from pathlib import Path
# Caller prepends the unchanged production PPM parser, binding parse/pixel.
def verify(data,phase):
    width,height,pixels=parse(data)
    def at(x,y):return pixel(width,height,pixels,x,y)
    for x,y,color in [(0,0,(24,28,38)),(40,40,(60,86,140)),(950,700,(244,246,251)),(80,160,(220,238,255))]:
        if at(x,y)!=color:raise ValueError(f'page sample {(x,y)}={at(x,y)}')
    if phase=='baseline':
        if at(80,450)!=(255,240,194):raise ValueError('waiting status absent')
        for x,y in [(100,330),(550,330)]:
            if at(x,y)!=(255,255,255):raise ValueError('editors not initially empty')
    elif phase=='preedit':
        blue=sum(at(x,y)==(40,80,180) for y in range(300,400) for x in range(70,250))
        if blue<3:raise ValueError('native preedit underline absent')
    elif phase=='final':
        if at(80,450)!=(199,238,212):raise ValueError('exact DOM cafe result absent')
        for left in [76,520]:
            ink=sum(max(at(x,y))<180 for y in range(310,360) for x in range(left,left+120))
            if ink<30:raise ValueError('editor text ink absent')
    else:raise ValueError('unknown phase')
if __name__=='__main__':
    try:verify(Path(sys.argv[1]).read_bytes(),sys.argv[2])
    except (ValueError,OSError) as error:sys.exit(str(error))
    print('diagnostic scanout barrier passed:',sys.argv[2])
