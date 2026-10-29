"""Common QMP navigation and sampled-display timing; no guest paint assumptions."""
STABLE_NS = 2_000_000_000
CAPTURE_INTERVAL_MS = 10
PROTOCOL = 'qmp-enter-display-v1'
PROFILE_WINDOW = 'qmp-enter-display-clock-monotonic-v1'

def native_profile_window(sample, timing):
    """Translate actual QMP observations, never collector/serial receipt time."""
    origin = sample.get('clock_origin_ns')
    if sample.get('clock') != 'CLOCK_MONOTONIC' or type(origin) is not int or origin <= 0:
        raise ValueError('missing explicit host monotonic origin')
    begin = timing['navigation_action_ns']
    end = timing['final_frame_capture_ns']
    if (sample['navigation_action_elapsed_ns'] != begin or sample['capture_elapsed_ns'] != end
        or timing['timing_protocol'] != PROTOCOL or not 0 <= begin <= end):
        raise ValueError('profile window does not match selected QMP frame')
    return dict(profile_start_ns=origin+begin, profile_end_ns=origin+end,
                profile_clock='CLOCK_MONOTONIC', profile_window=PROFILE_WINDOW)

def navigation_events(url):
    def key(code, down):
        return {'type':'key','data':{'down':down,'key':{'type':'qcode','data':code}}}
    commands = [[key('ctrl',True),key('l',True),key('l',False),key('ctrl',False)]]
    for char in url:
        code = {':':'semicolon','/':'slash','.':'dot','-':'minus'}.get(char,char)
        if code == char and not ('a' <= char <= 'z' or '0' <= char <= '9'):
            raise ValueError('unsupported benchmark URL character')
        events = [key(code,True),key(code,False)]
        if char == ':': events = [key('shift',True),*events,key('shift',False)]
        commands.append(events)
    commands.append([key('ret',True),key('ret',False)])
    return commands

class VisualTimeline:
    def __init__(self):
        self.navigation = None
        self.previous = None
        self.selected = None
        self.last = None
        self.max_gap_ns = 0

    def observe(self, begin, end, digest, nonblank, navigation=None):
        if begin > end or (self.previous and begin < self.previous['end']):
            raise ValueError('invalid or overlapping capture timestamps')
        if navigation is not None:
            if self.navigation is not None and self.navigation != navigation:
                raise ValueError('multiple navigation timestamps')
            if navigation > end: raise ValueError('navigation after capture')
            self.navigation = navigation
        current = dict(begin=begin,end=end,digest=digest,nonblank=nonblank)
        changed = False
        if self.navigation is not None and begin >= self.navigation:
            if self.previous:
                self.max_gap_ns = max(self.max_gap_ns, end-self.previous['begin'])
            if not self.previous or digest != self.previous['digest']:
                lower = max(self.navigation, self.previous['begin'] if self.previous else self.navigation)
                self.selected = dict(current,lower=lower)
                changed = True
        self.previous = current
        self.last = current
        return changed

    def result(self):
        if (self.selected is None or not self.selected['nonblank']
            or self.last['end']-self.selected['end'] < STABLE_NS):
            return None
        s = self.selected
        return dict(timing_protocol=PROTOCOL,
            duration_ms=(s['end']-self.navigation)/1e6,
            duration_lower_ms=(s['lower']-self.navigation)/1e6,
            duration_upper_ms=(s['end']-self.navigation)/1e6,
            observation_uncertainty_ms=(s['end']-s['lower'])/1e6,
            navigation_action_ns=self.navigation,
            final_frame_capture_begin_ns=s['begin'], final_frame_capture_ns=s['end'],
            content_sha256=s['digest'], stability_ns=self.last['end']-s['end'],
            capture_interval_ms=CAPTURE_INTERVAL_MS, max_capture_span_ms=self.max_gap_ns/1e6,
            endpoint='QMP Enter send to last changed displayed frame before 2s sampled visual stability')
