"""Locate the rendered circular play control inside an admitted audio surface."""
def play_button(frame, body):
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
        # Triangle at the center, bright disk around it, dark outside the disk.
        if not bright(cx,cy) and not bright(cx-3,cy) and bright(cx-9,cy-8) and bright(cx+8,cy+8):
            candidates.append((cx,cy))
    if len(candidates)!=1:raise ValueError('one rendered audio play control required')
    return candidates[0]
