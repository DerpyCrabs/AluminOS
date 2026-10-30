#!/usr/bin/env python3
"""Actual browser scanout barriers. The pinned HTTPS page owns the exact DOM comparison."""
import sys
from pathlib import Path
ARROW=['X','XX','XOX','XOOX','XOOOX','XOOOOX','XOOOOOX','XOOOOOOX',
       'XOOOOOOOX','XOOOOOOOOX','XOOOOOOOOOX','XOOOOOOOOOOX','XOOOOOOOOOOOX',
       'XOOOOOOOOOOOOX','XOOOOXXXXXXXXXX','XOOOXOOX','XOOX XOOX','XOX  XOOX',
       'XX    XOOX','X     XOOX','       XOOX','       XOOX','        XX','']
# Caller prepends the unchanged production PPM parser, binding parse/pixel.
def verify(data,phase):
    width,height,pixels=parse(data)
    def at(x,y):return pixel(width,height,pixels,x,y)
    def blank(left,right,top,bottom,pointer=None):
        for y in range(top,bottom):
            for x in range(left,right):
                expected=(255,255,255)
                if pointer:
                    dx,dy=x-pointer[0],y-pointer[1]
                    if 0<=dy<len(ARROW) and 0<=dx<len(ARROW[dy]) and ARROW[dy][dx]=='X':
                        expected=(0,0,0)
                if at(x,y)!=expected:return False
        return True
    for x,y,color in [(0,0,(24,28,38)),(40,40,(60,86,140)),(80,160,(220,238,255))]:
        if at(x,y)!=color:raise ValueError(f'page sample {(x,y)}={at(x,y)}')
    if phase=='resized':
        # The JS badge changes only for the actual 840x568 engine viewport;
        # CSS fixes it to the new lower/right edge, not the old clipped surface.
        for x,y,color in [(820,610,(32,160,144)),(870,600,(244,246,251)),(880,620,(24,28,38)),(950,700,(24,28,38)),(80,450,(199,238,212))]:
            if at(x,y)!=color:raise ValueError(f'resize sample {(x,y)}={at(x,y)}')
    else:
        for x,y,color in [(950,700,(244,246,251)),(940,710,(117,96,199))]:
            if at(x,y)!=color:raise ValueError(f'original viewport sample {(x,y)}={at(x,y)}')
    if phase in ('baseline','final','preedit','pinyin'):
        if at(80,450)!=(255,240,194):raise ValueError('unexpected early equality indicator')
        if any(at(x,y)!=(255,255,255) for y in range(310,360) for x in range(520,640)):
            raise ValueError('destination changed before clipboard action')
    if phase in ('baseline','final'):
        if at(80,450)!=(255,240,194):raise ValueError('waiting status absent')
        if any(at(x,y)!=(255,255,255) for y in range(310,360) for x in range(76,196)):
            raise ValueError('source not initially empty')
    elif phase in ('preedit','pinyin'):
        blue=sum(at(x,y)==(40,80,180) for y in range(300,400) for x in range(70,250))
        if blue < (40 if phase=='pinyin' else 3):raise ValueError('native preedit underline absent or too short')
    elif phase=='source-focus':
        if at(80,450)!=(230,214,255):raise ValueError('source DOM focus absent')
        if not blank(90,196,310,360,(100,330)):
            raise ValueError('source changed before focused typing')
    elif phase=='focus':
        if at(80,450)!=(255,214,231):raise ValueError('destination DOM focus absent')
        if not blank(540,640,310,360,(550,330)):
            raise ValueError('destination changed before focused paste')
    elif phase=='resized':
        pass  # geometry and exact live JS viewport verified above
    elif phase in ('edited','chrome'):
        if at(80,450)!=(199,238,212):raise ValueError('exact DOM cafe result absent')
        for left in [76,520]:
            ink=sum(max(at(x,y))<180 for y in range(310,360) for x in range(left,left+120))
            if ink<30:raise ValueError('editor text ink absent')
        if phase=='chrome':
            ink=sum(max(at(x,y))<180 for y in range(38,62) for x in range(80,112))
            if ink<50:raise ValueError('native URL Chinese glyph ink absent')
            if any(at(x,y)!=(255,255,255) for y in range(38,62) for x in range(125,400)):
                raise ValueError('URL field did not replace selected address')
    else:raise ValueError('unknown phase')
if __name__=='__main__':
    try:verify(Path(sys.argv[1]).read_bytes(),sys.argv[2])
    except (ValueError,OSError) as error:sys.exit(str(error))
    print('browser scanout barrier passed:',sys.argv[2])
