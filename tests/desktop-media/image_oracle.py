"""Finite four-quadrant PNG output oracle, independent of HTTP success."""
COLORS=((220,40,60),(30,160,80),(30,100,230),(240,190,20))
EXACT={color:i for i,color in enumerate(COLORS)}
def quadrants(width,height,pixels,region,rotation=0):
    if rotation not in (0,90) or len(pixels)!=width*height*3 or len(region)!=4:return None
    left,top,w,h=region
    if min(left,top)<0 or min(w,h)<=0 or left+w>width or top+h>height:return None
    counts=[0]*4;xs=[0]*4;ys=[0]*4;bounds=[[width,height,0,0] for _ in COLORS]
    for y in range(top,top+h):
        for x in range(left,left+w):
            offset=(y*width+x)*3;rgb=tuple(pixels[offset:offset+3]);index=EXACT.get(rgb)
            if index is None and max(rgb)-min(rgb)>=20:
                index=next((i for i,color in enumerate(COLORS) if all(abs(a-b)<=8 for a,b in zip(rgb,color))),None)
            if index is None:continue
            counts[index]+=1;xs[index]+=x;ys[index]+=y
            b=bounds[index];b[0]=min(b[0],x);b[1]=min(b[1],y);b[2]=max(b[2],x+1);b[3]=max(b[3],y+1)
    if min(counts)<4096:return None
    centers=[(xs[i]/counts[i],ys[i]/counts[i]) for i in range(4)]
    tl,tr,bl,br=(0,1,2,3) if rotation==0 else (2,0,3,1)
    if not (centers[tl][0]+16<centers[tr][0] and centers[bl][0]+16<centers[br][0] and centers[tl][1]+16<centers[bl][1] and centers[tr][1]+16<centers[br][1]):return None
    box=[min(b[0] for b in bounds),min(b[1] for b in bounds),max(b[2] for b in bounds),max(b[3] for b in bounds)]
    aspect=(box[2]-box[0])/(box[3]-box[1]);expected=320/180 if rotation==0 else 180/320
    if abs(aspect-expected)>.1:return None
    return {'rotation':rotation,'bounds':box,'counts':counts,'centers':centers}
