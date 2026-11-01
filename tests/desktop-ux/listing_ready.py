"""Pure current-frame gate for physical actions on normal explorer rows."""
import oracle
import re


class ResponseSeen:
    """First HOST observation of one exact guest response in an append-only log."""
    def __init__(self,path,request_after):
        if type(request_after) is not int or request_after<0:raise ValueError('invalid response log boundary')
        self.path=path;self.request_after=request_after;self.seen_ns=None;self.offset=None;self.line=None
    def observe(self,requests,now):
        if self.seen_ns is not None:
            if requests[self.offset:self.offset+len(self.line)]!=self.line:raise ValueError('observed navigation response identity changed')
            return True
        match=re.search(rf'(?m)^DERP GET {re.escape(self.path)} status=200(?=\r?\n|$)',requests[self.request_after:])
        if match is None:return False
        self.seen_ns=now();self.offset=self.request_after+match.start();self.line=match[0]
        # requests was read AFTER the current capture. Even a valid old table
        # with the same row count cannot qualify on this observation's frame.
        return False
    def receipt(self):
        return {'path':self.path,'request_after':self.request_after,'response_offset':self.offset,
                'response_line':self.line,'response_seen_ns':self.seen_ns}


def escape_completed(serial,view,after):
    tail=serial[after:];adopted=list(re.finditer(rf'Shell input adopted view={view} token=([1-9]\d*) key=27 label=0 down=([01])(?=\r?\n|$)',tail))
    if len(adopted)!=2 or [m[2] for m in adopted]!=['1','0'] or adopted[0][1]==adopted[1][1]:
        raise ValueError('fresh Escape adoption pair required')
    for match in adopted:
        completed=list(re.finditer(rf'Shell input completed view={view} token={match[1]} status=(\d+)(?=\r?\n|$)',tail))
        if len(completed)!=1 or completed[0][1]!='0' or completed[0].start()<match.end():
            raise ValueError('fresh Escape completion required')


def ready(frame,serial,view,bounds,*,after_ns,capture_start_ns,capture_end_ns,expected_count=None,escape_after=None):
    # A capture which merely FINISHES after Escape may have sampled before it.
    if not 0<=after_ns<capture_start_ns<=capture_end_ns:
        raise ValueError('listing capture is not fresh after the action')
    if escape_after is not None:escape_completed(serial,view,escape_after)
    if tuple(oracle.focused_bounds(frame))!=tuple(bounds):
        raise ValueError('listing foreground geometry differs')
    body=oracle.latest_proof(serial,view)
    overlay=oracle.latest_proof(serial,2,'overlay')
    for kind,proof in [('body',body),('overlay',overlay)]:
        if proof is None:raise ValueError('missing current listing '+kind)
        if oracle.fingerprint(frame,proof['regions'])!=(proof['source'],proof['count']):
            raise ValueError('current listing '+kind+' does not match scanout')
    # Preserve the existing normal-table palette and measured icon geometry.
    # A valid native body alone also describes a blurred/modal page.
    centers=oracle.row_centers(frame,oracle.body_bounds(bounds))
    if expected_count is not None and len(centers)!=expected_count:
        raise ValueError('normal listing row population not restored')
    return {'view':view,'bounds':list(bounds),'centers':centers,
            'capture_start_ns':capture_start_ns,'capture_end_ns':capture_end_ns,
            'after_ns':after_ns,'body_offset':body['offset'],'overlay_offset':overlay['offset']}
