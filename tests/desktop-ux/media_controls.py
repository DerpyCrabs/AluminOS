"""Locate the rendered circular play control inside an admitted audio surface."""
def playback_button(frame, body):
    width,height,pixels=frame
    x,y,w,h=body
    if min(x,y)<0 or min(w,h)<=0 or x+w>width or y+h>height:
        raise ValueError('audio surface outside frame')
    def bright(px,py):
        offset=(py*width+px)*3
        return min(pixels[offset:offset+3])>=220
    remaining={(px,py) for py in range(y,y+h) for px in range(x,x+w) if bright(px,py)}
    candidates=[]
    while remaining:
        start=remaining.pop();pending=[start];component=[start]
        while pending:
            px,py=pending.pop()
            for neighbor in ((px-1,py),(px+1,py),(px,py-1),(px,py+1)):
                if neighbor in remaining:
                    remaining.remove(neighbor);pending.append(neighbor);component.append(neighbor)
        left=min(p[0] for p in component);right=max(p[0] for p in component)
        top=min(p[1] for p in component);bottom=max(p[1] for p in component)
        bw,bh=right-left+1,bottom-top+1
        if not (28<=bw<=48 and abs(bw-bh)<=2 and .50<len(component)/(bw*bh)<.85):continue
        cx,cy=(left+right)//2,(top+bottom)//2
        # Classify the glyph inside the disk. Both Play and Pause have a
        # dark center at some pixel alignments; that alone cannot authorize a click.
        dark={(px,py) for py in range(cy-9,cy+10) for px in range(cx-9,cx+10)
              if max(pixels[(py*width+px)*3:(py*width+px)*3+3])<=100}
        glyphs=[]
        while dark:
            pending=[dark.pop()];glyph=[]
            while pending:
                px,py=pending.pop();glyph.append((px,py))
                for neighbor in ((px-1,py),(px+1,py),(px,py-1),(px,py+1)):
                    if neighbor in dark:dark.remove(neighbor);pending.append(neighbor)
            if len(glyph)>=8:glyphs.append(glyph)
        if len(glyphs)==1:
            candidates.append({'point':(cx,cy),'state':'paused'})
        elif len(glyphs)==2:
            bars=sorted(glyphs,key=lambda g:min(p[0] for p in g))
            boxes=[(min(p[0] for p in g),max(p[0] for p in g),min(p[1] for p in g),max(p[1] for p in g)) for g in bars]
            if all(box[1]-box[0]<=6 and box[3]-box[2]>=8 for box in boxes) and boxes[0][1]<boxes[1][0]:
                candidates.append({'point':(cx,cy),'state':'playing'})
    if len(candidates)!=1:raise ValueError('one rendered audio playback control required')
    return candidates[0]


def play_button(frame,body):
    control=playback_button(frame,body)
    if control['state']!='paused':raise ValueError('audio is already playing')
    return control['point']
