"""Bounded x86 raster checks for the authenticated 1024x768 workspace fixture."""
def default_dark_actions(frame):
    width,height,pixels=frame
    if (width,height)!=(1024,768) or len(pixels)!=width*height*3:
        raise ValueError('closed workspace extent required')
    def pixel(x,y):return tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])
    background=(40,40,40);border=(92,92,92)
    if pixel(1000,10)!=background:raise ValueError('default dark panel required')
    runs=[];start=None
    for x in range(500,951):
        if pixel(x,6) in (border,(69,69,69)):
            if start is None:start=x
        elif start is not None:runs.append((start,x));start=None
    if start is not None or len(runs)!=3:raise ValueError('three distinct action borders required')
    for index,(left,right) in enumerate(runs):
        edge=pixel(left,6)
        if edge!=border and not (index==2 and edge==(69,69,69)):raise ValueError('enabled Server and Tile required')
        if not 40<=right-left<=160:raise ValueError('bounded action width required')
        if any(pixel(x,y)!=edge for y in (6,32) for x in range(left,right)):
            raise ValueError('complete horizontal action border required')
        if any(pixel(x,y)!=edge for x in (left,right-1) for y in range(6,33)):
            raise ValueError('complete vertical action border required')
        if any(pixel(x,y)!=background for x in (left-1,right) for y in (5,33)):
            raise ValueError('isolated action enclosure required')
    if any(not 6<=runs[i+1][0]-runs[i][1]<=24 for i in range(2)):
        raise ValueError('distinct ordered action gaps required')
    result=dict(zip(('server','tile','restore'),[((left+right-1)//2,20) for left,right in runs]))
    if pixel(runs[2][0],6)!=border:result['restore']=None
    return result


def launcher_text(frame,foreground,background):
    """Thin x86 glyphs may have only antialiased pixels: require near-ink contrast."""
    width,height,pixels=frame
    if (width,height)!=(1024,768) or len(pixels)!=width*height*3:return False
    direction=tuple(ink-bg for ink,bg in zip(foreground,background))
    magnitude=sum(v*v for v in direction)
    if magnitude<3*32*32:return False
    points=[];backdrop=0
    for y in range(386,410):
        for x in range(50,275):
            value=tuple(pixels[(y*width+x)*3:(y*width+x)*3+3])
            if value==background:backdrop+=1
            alpha=sum((a-bg)*v for a,bg,v in zip(value,background,direction))/magnitude
            residual=max(abs(a-(bg+alpha*v)) for a,bg,v in zip(value,background,direction))
            if .75<=alpha<=1.02 and residual<=3:points.append((x,y))
    return (len(points)>=24 and len({x for x,y in points})>=6
            and len({y for x,y in points})>=3 and backdrop>=225*24//2)
