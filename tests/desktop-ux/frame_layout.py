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
            self.pending={'id':event['operation'],'count':event['detail']&0xffffffff,'control_count':(event['detail']>>32)&0xffff,'popup_count':event['detail']>>48,'popups':{},'output':None,'controls':{},'windows':{},'guest_ns':event['guest_ns']}
        elif kind=='layout-output' and self.pending is not None:
            extent=(event['operation']>>32,event['operation']&0xffffffff)
            if self.pending['output'] is not None or event['detail']!=self.pending['id'] or min(extent)<=0:self.pending=None
            else:self.pending['output']=extent
        elif kind in ('layout-window','layout-control','layout-popup') and self.pending is not None:
            entries=self.pending[{'layout-window':'windows','layout-control':'controls','layout-popup':'popups'}[kind]]
            view=event['view'];position=event['operation'];extent=event['detail']
            signed=lambda n:n if n<0x80000000 else n-0x100000000
            bounds=(signed(position>>32),signed(position&0xffffffff),extent>>32,extent&0xffffffff)
            if view in entries or min(bounds[2:])<=0:
                self.pending=None
            else:entries[view]=bounds
        elif kind=='layout-end' and self.pending is not None:
            pending=self.pending;self.pending=None
            if event['operation']!=pending['id'] or len(pending['windows'])!=pending['count']:return
            if len(pending['controls'])!=pending['control_count'] or len(pending['popups'])!=pending['popup_count']:return
            if event['detail']!=0 and event['detail'] not in pending['windows']:return
            pending['focused']=event['detail'];pending['sequence']=sequence
            self.current=pending
    def focused_bounds(self):
        if self.current is None:raise ValueError('no complete presented layout')
        bounds=self.current['windows'].get(self.current['focused'])
        if bounds is None:raise ValueError('no presented focused window')
        return bounds
