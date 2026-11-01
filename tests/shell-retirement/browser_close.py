"""One controlled resource-cleanup case for an existing owned desktop Flow."""
from pathlib import Path
import re

FIXTURE=Path(__file__).with_name('fixtures')/'browser-close.html'
PATH='/assets/shell-retirement.html'
URL='https://aluminos.test'+PATH


def ready(frame,serial,requests,view,body,oracle):
    # Every input is fresh after launcher submission. The root only paints green
    # after its own and both descendants' idle/mutation/microtask/fetch signals.
    launches=re.findall(r'\bshell-created id=(\d+) view=(\d+)(?=\s|$)',serial)
    if len(launches)!=1 or int(launches[0][0])<=0 or int(launches[0][1])!=view:return False
    for suffix in ('','?depth=1','?depth=2'):
        if not re.search(r'GET '+re.escape(PATH+suffix)+r' status=200(?=\s|$)',requests):return False
    if len(re.findall(r'GET /api/events/stream status=200(?=\s|$)',requests))<3:return False
    # This document log exists only in the optional shell-input probe image.
    # Normal images prove identity through launch, HTTP, body and ready pixels.
    documents=re.findall(r'Shell browser document view='+str(view)+r' id=\d+ complete=(\w+) url=(\S+)',serial)
    if documents and ('true',URL) not in documents:return False
    x,y,w,h=body
    if w<344 or h<160:return False
    width,height,pixels=frame
    left,top=x+24,y+80
    if left<0 or top<0 or left+320>width or top+80>height:return False
    count=sum(pixels[(py*width+px)*3:(py*width+px)*3+3]==bytes((30,160,80))
              for py in range(top,top+80) for px in range(left,left+320))
    return count>=22000 and oracle.attest(frame,serial,view)['available']


def cancellation(serial,view,offset):
    fresh=serial[offset:]
    match=re.search(r'Shell retirement cancel view='+str(view)+r' requests=(\d+) controllers=(\d+)',fresh)
    if not match or int(match[1])<3:raise ValueError('three owned streamed fetches were not pending at close')
    tail=fresh[match.end():]
    ids=re.findall(r'https request=(\d+) error=Cancelled(?=\s|$)',tail)
    if len(set(ids))<3:raise ValueError('missing actual pending fetch cancellations')
    for request in set(ids):
        if not re.search(r'browser-response id='+request+r' finish=6(?=\s|$)',tail):
            raise ValueError('cancelled request lacks response completion: '+request)
    return {'view':view,'pending_requests':int(match[1]),'controllers':int(match[2]),'cancelled_requests':sorted(set(map(int,ids)))}


def exercise(flow):
    """Use normal Flow launch/input/readiness/close; no new runner or VM mode."""
    # The caller uses the already-owned Session and installs FIXTURE at PATH in
    # its copied backend dist/client before starting that backend.
    oracle=__import__('oracle')
    flow.open_launcher()
    frame,_,field=flow.wait('retirement-launcher',lambda f,s,r:oracle.launcher_address(f))
    offset=len(flow.s.serial());request_offset=len(flow.s.requests());x,y,w,h=field
    flow.click(x+w//2,y+h//2);flow.chord('ctrl','a');flow.type(URL);flow.key('ret')
    identity={}
    def loaded(frame,serial,requests):
        fresh=serial[offset:];rows=re.findall(r'shell-created id=(\d+) view=(\d+)',fresh)
        if len(rows)!=1:return False
        app,view=map(int,rows[0]);bounds=oracle.focused_bounds(frame)
        if not ready(frame,fresh,requests[request_offset:],view,oracle.body_bounds(bounds),oracle):return False
        identity.update(app=app,view=view,bounds=bounds,role='browser');return True
    _,_,_=flow.wait('controlled-browser-retirement-ready',loaded,45)
    view=identity['view'];flow.windows[view]=identity
    if view not in flow.order:flow.order.append(view)
    flow.foreground=view
    close_offset=len(flow.s.serial())
    # Existing close requires the fresh ordered cancel/collected/barrier/closed
    # chain and removes the identity only after that real completion.
    closed=flow.close(view)
    return {'fixture':URL,'ready':identity,'retirement':closed,
            'fetch_cancellation':cancellation(flow.s.serial(),view,close_offset),
            'scope':'controlled browser resources; not external Google identity'}
