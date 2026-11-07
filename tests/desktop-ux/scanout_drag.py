"""Real window drag from a completed layout; host pacing never catches up in bursts."""


def point_events(x,y,extent):
    width,height=extent
    if min(width,height)<=1 or not (0<=x<width and 0<=y<height):
        raise ValueError('pointer outside output')
    return [{'type':'abs','data':{'axis':axis,'value':round(value*32767/(size-1))}}
            for axis,value,size in [('x',x,width),('y',y,height)]]


def ready(layout):
    return layout is not None and layout['focused'] in layout['windows']


class Drag:
    def __init__(self,layout,start_ns,duration_ns=6_000_000_000,rate=60,cycle_ns=2_000_000_000):
        if not (isinstance(rate,int) and 0<rate<=1000 and duration_ns>0 and cycle_ns>0):
            raise ValueError('invalid drag cadence')
        self.rate=rate;self.cycle_ns=cycle_ns
        if not ready(layout):
            raise ValueError('presented focused window required')
        self.view=layout['focused'];self.bounds=layout['windows'][self.view]
        self.layout_sequence=layout.get('sequence',0)
        self.extent=layout['output'];x,y,w,h=self.bounds
        if min(w,h)<80 or x<0 or y<0 or x+w>self.extent[0] or y+h>self.extent[1]:
            raise ValueError('unsupported presented window geometry')
        self.amplitude=min(x,self.extent[0]-x-w,64)
        if self.amplitude<16: raise ValueError('insufficient horizontal drag room')
        self.point=(x+20,y+18) # Same title region used by desktop UX geometry tests.
        self.start_ns=start_ns;self.end_ns=start_ns+duration_ns
        self.period_ns=1_000_000_000//rate;self.next_ns=start_ns
        self.sent=0;self.late=0;self.max_late_ns=0;self.finished=False
    def begin(self):
        return point_events(*self.point,self.extent)+[{'type':'btn','data':{'button':'left','down':True}}]
    def step(self,now):
        if self.finished or now<self.next_ns:return None
        if now>=self.end_ns:
            self.finished=True
            return point_events(*self.point,self.extent)+[{'type':'btn','data':{'button':'left','down':False}}]
        late=max(0,now-self.next_ns);self.max_late_ns=max(self.max_late_ns,late)
        self.late+=late//self.period_ns
        self.next_ns=self.next_ns+self.period_ns if late<self.period_ns else now+self.period_ns
        # Four linear legs per cycle, starting and ending at origin.
        phase=4*((now-self.start_ns)%self.cycle_ns)/self.cycle_ns
        delta=phase if phase<1 else 2-phase if phase<3 else phase-4
        self.sent+=1
        return point_events(self.point[0]+round(self.amplitude*delta),self.point[1],self.extent)
    def summary(self):
        return dict(view=self.view,bounds=self.bounds,extent=self.extent,layout_sequence=self.layout_sequence,start_host_ns=self.start_ns,
                    end_host_ns=self.end_ns,events=self.sent,host_missed_periods=self.late,
                    max_host_late_ns=self.max_late_ns,finished=self.finished,
                    rate_hz=self.rate,cycle_ns=self.cycle_ns,duration_ns=self.end_ns-self.start_ns)


def inspect(events,drag):
    from frame_layout import Layouts
    from scanout_samples import distribution
    shown_kind='gpu-presented' if any(r['kind']=='gpu-presented' for r in events) else 'scanout-begun'
    layouts=Layouts();observed=[];last_sequence=0;present=None
    explicit=any(r['kind']=='layout-presented' for r in events);completed={}
    initial=tuple(drag['bounds']);view=drag['view']
    for row in events:
        if row['kind']==shown_kind:
            completed[(row['view'],row['operation'])]=row
            if not explicit and row['view']==0:present=row
        if row['kind']=='layout-presented':
            present=completed.get((row['view'],row['operation']))
            if present is None:raise ValueError('layout lacks matching output retirement')
        layouts.observe(row);layout=layouts.current
        if layout is None or layout['sequence']==last_sequence:continue
        last_sequence=layout['sequence']
        if last_sequence<drag.get('layout_sequence',0):continue
        if view not in layout['windows']:raise ValueError('dragged window disappeared')
        bounds=tuple(layout['windows'][view])
        if bounds[1:]!=initial[1:]:raise ValueError('drag changed non-horizontal geometry')
        if present is not None:observed.append((bounds,present))
    moved=[(b,r) for b,r in observed if b!=initial]
    if len({b[0] for b,_ in moved})<2:raise ValueError('no repeated presented window motion')
    if not observed or abs(observed[-1][0][0]-initial[0])>1:
        raise ValueError('drag did not return to its initial position')
    first=moved[0][1]['guest_ns'];last=observed[-1][1]['guest_ns']
    active=[r for r in events if first<=r['guest_ns']<=last]
    if any(b['sequence']!=a['sequence']+1 for a,b in zip(active,active[1:])):
        raise ValueError('incomplete trace during window motion')
    outputs={r['view'] for _,r in observed} if explicit else {0}
    shown=[r for r in active if r['kind']==shown_kind and r['view'] in outputs]
    return {'presented_geometry_changes':len(moved),'active_presentations':len(shown),
            'active_guest_ns':last-first,'final_bounds':observed[-1][0],
            'active_sequences_complete':True,
            'first_presentation_sequence':shown[0]['sequence'],'last_presentation_sequence':shown[-1]['sequence'],
            'observed_interval_ns':distribution([b['guest_ns']-a['guest_ns'] for a,b in zip(shown,shown[1:])]),
            'gpu_delta_ticks':distribution([b['detail']-a['detail'] for a,b in zip(shown,shown[1:])]),
            'scope':'Real presented window movement; no per-input latency or refresh acceptance yet.'}
