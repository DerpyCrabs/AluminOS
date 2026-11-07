# SPDX-License-Identifier: MIT
"""Exercise the real game's bindings; observe authoritative player/camera state."""
import json
import re
import time


def poses(serial):
    return [tuple(map(int,row)) for row in re.findall(r'^Viewpos: \((-?\d+) (-?\d+) (-?\d+)\) (-?\d+) (-?\d+) (-?\d+)\s*$',serial,re.M)]


def validate(samples):
    if len(samples)!=4 or any(len(p)!=6 for p in samples):raise ValueError('incomplete gameplay samples')
    if samples[0][:2]==samples[1][:2]:raise ValueError('forward binding did not move the player')
    turns=[(samples[i+1][4]-samples[i][4])%360 for i in (1,2)]
    if not all(5<t<355 for t in turns) or abs(turns[0]-turns[1])>2:
        raise ValueError('repeated unbounded mouse motion did not produce equal camera turns')
    return dict(verified=True,keyboard_movement=True,relative_mouse=True,positions=samples,yaw_deltas=turns,
                motion_counts_per_turn=4000,physical_image_verified=False)


def exercise(qmp,read_serial,directory):
    def key(name,down):
        qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
    def tap(name):
        key(name,True);key(name,False);time.sleep(.05)
    def command(text):
        for ch in text:
            if ch=='_':
                key('shift',True)
                try:tap('minus')
                finally:key('shift',False)
            else:tap('spc' if ch==' ' else ch)
        tap('ret')
    def sample():
        before=len(poses(read_serial()));command('viewpos');deadline=time.monotonic()+10
        while time.monotonic()<deadline:
            rows=poses(read_serial())
            if len(rows)>before:return rows[-1]
            time.sleep(.05)
        raise RuntimeError('game did not report connected player state')
    # Timedemo ends in the disconnected console. Load the stock start map,
    # then reopen its console after the map's automatic transition to gameplay.
    command('map start');time.sleep(1.0);tap('grave_accent');time.sleep(.2)
    command('sensitivity 1')
    samples=[sample()]
    tap('grave_accent');time.sleep(.2)
    key('w',True)
    try:time.sleep(.4)
    finally:key('w',False)
    tap('grave_accent');samples.append(sample())
    for _ in range(2):
        tap('grave_accent');time.sleep(.2)
        for _ in range(20):
            qmp.call('input-send-event',{'events':[{'type':'rel','data':{'axis':'x','value':200}}]})
            time.sleep(.02)
        time.sleep(.2);tap('grave_accent');samples.append(sample())
    report=validate(samples)
    (directory/'gameplay-input.json').write_text(json.dumps(report,indent=2))
    command('bind f12 screenshot');command('scr_conspeed 100000')
    tap('grave_accent');time.sleep(.2);tap('f12')
    deadline=time.monotonic()+10
    while time.monotonic()<deadline:
        names=re.findall(r'Wrote (vkQuake[^\r\n/]*\.png)',read_serial())
        if names:
            name=names[-1]
            if not re.fullmatch(r'[A-Za-z0-9_.-]+\.png',name):raise ValueError('unsafe screenshot filename')
            (directory/'game-screenshot.json').write_text(json.dumps(dict(filename=name,physical_image_verified=False)))
            break
        time.sleep(.05)
    else:raise RuntimeError('game did not acknowledge screenshot')
    tap('grave_accent')
    return report
