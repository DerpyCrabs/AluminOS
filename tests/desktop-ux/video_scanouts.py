"""Join selected decoded-frame identities to completed native output commands.

For the controlled, single-video fullscreen fixture only: the raster metadata
names selected video resources, not a visibility proof for arbitrary web pages.
"""
from scanout_samples import distribution


def summarize(events,page,output,first,last):
    paints={};images={};timing={};clocks={};frames={};shown=[]
    for e in events:
        kind=e['kind'];key=(e['view'],e['operation']);value=e['detail']
        if kind=='gpu-paint-video':
            paints.setdefault(key,set()).add(value)
        elif kind=='video-frame-timing':
            stamp=e['operation'];stamp=stamp if stamp<2**63 else stamp-2**64
            sample=(stamp,value)
            if e['view'] in timing and timing[e['view']]!=sample:raise ValueError('video identity changed timing')
            timing[e['view']]=sample
        elif kind in ('video-clock-observed','video-clock-media','video-clock-state'):
            clock=clocks.setdefault((e['operation'],e['view']),{})
            if kind in clock:raise ValueError('duplicate video clock field')
            clock[kind]=value
        elif kind=='gpu-paint-image':
            if value in images:raise ValueError('reused publication identity')
            images[value]=(e['view'],frozenset(paints.get(key,())),e['operation'])
        elif e['view']==output:
            if kind=='gpu-encode-start':
                if key in frames:raise ValueError('duplicate output encoding')
                frames[key]=dict(images=[],count=None,submitted=False)
            elif kind in ('gpu-source-image','gpu-source-count','gpu-submitted','gpu-presented'):
                f=frames.get(key)
                if f is None:
                    if e['sequence']<first:continue
                    raise ValueError('missing scanout provenance')
                if kind=='gpu-source-image':
                    if f['submitted'] or f['count'] is not None or value not in images:raise ValueError('invalid source provenance')
                    f['images'].append(value)
                elif kind=='gpu-source-count':
                    if f['count'] is not None or f['submitted']:raise ValueError('invalid source count')
                    f['count']=value
                elif kind=='gpu-submitted':
                    if f['submitted']:raise ValueError('duplicate submission')
                    f['submitted']=True
                else:
                    if not f['submitted'] or f['count']!=len(f['images']):raise ValueError('incomplete scanout provenance')
                    if first<=e['sequence']<=last:
                        videos=set().union(*(images[i][1] for i in f['images'] if images[i][0]==page))
                        if len(videos)>1:raise ValueError('fixture must contain one selected video frame')
                        video=next(iter(videos),None)
                        if video is not None and video not in timing:raise ValueError('missing decoded timing')
                        row=dict(sequence=e['sequence'],scanout=e['operation'],hardware_ns=value,retirement_observed_ns=e['guest_ns'],video=video,
                                 media_ns=timing[video][0] if video is not None else None)
                        if video is not None:
                            samples={images[i][2] for i in f['images'] if images[i][0]==page and video in images[i][1]}
                            if len(samples)!=1:raise ValueError('ambiguous video clock raster')
                            clock=clocks.get((next(iter(samples)),video),{})
                            if set(clock)!=set(('video-clock-observed','video-clock-media','video-clock-state')):raise ValueError('missing video clock evidence')
                            signed=lambda n:n if n<2**63 else n-2**64
                            sampled=signed(clock['video-clock-observed']);media=signed(clock['video-clock-media'])
                            latency=e['guest_ns']-sampled
                            if latency<0:raise ValueError('incompatible sample and presentation clock domains')
                            state=clock['video-clock-state'];audio_advancing=state&3==3
                            row.update(clock_epoch=state>>2,audio_advancing=audio_advancing,
                                       sample_to_retirement_observation_ns=latency,
                                       audio_media_at_sample_ns=media,
                                       observed_av_lag_ns=media+latency-row['media_ns'] if audio_advancing else None)
                        shown.append(row)
                    del frames[key]
    changes=[];previous=None
    for row in shown:
        if row['video'] is not None and row['video']!=previous:changes.append(row)
        previous=row['video']
    if len(changes)<2:raise ValueError('missing distinct decoded frames on output')
    if any(b['hardware_ns']<=a['hardware_ns'] for a,b in zip(shown,shown[1:])):raise ValueError('presentation clock regressed')
    if any(b['media_ns']<=a['media_ns'] for a,b in zip(changes,changes[1:])):raise ValueError('media clock regressed within playback interval')
    duration=changes[-1]['hardware_ns']-changes[0]['hardware_ns']
    media_duration=changes[-1]['media_ns']-changes[0]['media_ns']
    advancing=[r for r in shown if r.get('audio_advancing')]
    if len({r['clock_epoch'] for r in advancing})>1:raise ValueError('audio clock epoch changed within playback interval')
    steady=[r['observed_av_lag_ns'] for r in shown if r.get('audio_advancing') and r['media_ns']>=250000000]
    return dict(audio_clock_frames=sum(r.get('audio_advancing',False) for r in shown),
                steady_observed_av_lag_ns=distribution(steady),steady_min_av_lag_ns=min(steady) if steady else None,
                steady_absolute_av_lag_ns=distribution([abs(v) for v in steady]),
                distinct_decoded_frames=len({r['video'] for r in changes}),changes=len(changes),completed_scanouts=len(shown),
                scanouts_without_video=sum(r['video'] is None for r in shown),hardware_duration_ns=duration,
                media_duration_ns=media_duration,presentation_drift_ns=duration-media_duration,
                decoded_change_intervals_per_second=(len(changes)-1)*1e9/duration,
                hardware_intervals_ns=distribution([b['hardware_ns']-a['hardware_ns'] for a,b in zip(changes,changes[1:])]),
                media_intervals_ns=distribution([b['media_ns']-a['media_ns'] for a,b in zip(changes,changes[1:])]),frames=shown,
                scope='Selected decoded-frame identities in immutable page rasters sampled by completed output commands, for the single visible fullscreen video fixture. Device retirement timestamps for cadence. A/V lag extrapolates the audio-driven unit-rate media clock to guest observation of retirement, including polling delay; not an acoustic or physical monitor measurement.')
