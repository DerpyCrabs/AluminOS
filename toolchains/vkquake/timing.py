# SPDX-License-Identifier: MIT
"""Strict parsing of the shared, post-timedemo frame interval report."""
import math
import re
import statistics


def parse(serial):
    headers=re.findall(r'^timedemo-timing frames=(\d+) samples=(\d+) overflow=([01]) width=(\d+) height=(\d+) vsync=([01]) msaa=(\d+) seconds=([0-9.]+)$',serial,re.M)
    if not headers:return None
    if len(headers)!=1 or serial.splitlines().count('timedemo-timing-end')!=1:
        raise ValueError('incomplete or ambiguous frame timing report')
    frames,count,overflow,width,height,vsync,msaa=map(int,headers[0][:7]);seconds=float(headers[0][7])
    rows=re.findall(r'^timedemo-frame (\d+) ([0-9.]+)$',serial,re.M)
    if overflow or not frames or frames!=count or count!=len(rows) or width<=0 or height<=0:
        raise ValueError('frame timing coverage mismatch')
    intervals=[]
    for index,(ordinal,value) in enumerate(rows):
        sample=float(value)
        if int(ordinal)!=index or not math.isfinite(sample) or sample<0:raise ValueError('invalid frame interval')
        intervals.append(sample)
    if not math.isfinite(seconds) or seconds<=0 or not math.isclose(sum(intervals),seconds,rel_tol=1e-7,abs_tol=count*1e-9):
        raise ValueError('frame intervals do not cover the measured duration')
    ordered=sorted(intervals)
    return dict(frames=frames,seconds=seconds,fps=frames/seconds,width=width,height=height,vsync=vsync,msaa=msaa,
                frame_ms=dict(min=ordered[0]*1000,median=statistics.median(ordered)*1000,
                              p95=ordered[math.ceil(count*.95)-1]*1000,p99=ordered[math.ceil(count*.99)-1]*1000,max=ordered[-1]*1000),
                intervals_seconds=intervals)


def present_mode(serial, vsync):
    # Later map changes may recreate the swapchain. Only the mode in effect
    # before the measured interval belongs to this result.
    modes=re.findall(r'Using (FIFO|MAILBOX|IMMEDIATE) present mode',
                     serial.split('timedemo-timing frames=',1)[0])
    if not modes:raise ValueError('missing actual Vulkan present mode')
    if vsync==0 and modes[-1]!='IMMEDIATE':
        raise ValueError('uncapped comparison requires actual IMMEDIATE presentation')
    return modes[-1]
