"""Consume complete scanout transactions, never requested/model geometry."""
class Layouts:
    def __init__(self):
        self.pending=None
        self.current=None
        self.sequence=0
    def observe(self,event):
        sequence=event['sequence']
        if sequence<=self.sequence:return
        if sequence!=self.sequence+1:self.pending=None
        self.sequence=sequence
        kind=event['kind']
        if kind=='layout-begin':
            self.pending={'id':event['operation'],'count':event['detail']&0xffffffff,'control_count':event['detail']>>32,'controls':{},'windows':{},'guest_ns':event['guest_ns']}
        elif kind in ('layout-window','layout-control') and self.pending is not None:
            entries=self.pending['windows' if kind=='layout-window' else 'controls']
            view=event['view'];position=event['operation'];extent=event['detail']
            signed=lambda n:n if n<0x80000000 else n-0x100000000
            bounds=(signed(position>>32),signed(position&0xffffffff),extent>>32,extent&0xffffffff)
            if view in entries or min(bounds[2:])<=0:
                self.pending=None
            else:entries[view]=bounds
        elif kind=='layout-end' and self.pending is not None:
            pending=self.pending;self.pending=None
            if event['operation']!=pending['id'] or len(pending['windows'])!=pending['count']:return
            if len(pending['controls'])!=pending['control_count']:return
            if event['detail']!=0 and event['detail'] not in pending['windows']:return
            pending['focused']=event['detail'];pending['sequence']=sequence
            self.current=pending
    def focused_bounds(self):
        if self.current is None:raise ValueError('no complete presented layout')
        bounds=self.current['windows'].get(self.current['focused'])
        if bounds is None:raise ValueError('no presented focused window')
        return bounds
