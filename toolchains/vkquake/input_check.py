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


def key_event(qmp,name,down):
    qmp.call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})


def tap_key(qmp,name):
    # Separate make/break deliveries, as required by real guest input polling.
    key_event(qmp,name,True)
    try:time.sleep(.02)
    finally:key_event(qmp,name,False)
    time.sleep(.03)


def toggle_console(qmp):
    tap_key(qmp,'grave_accent');time.sleep(.2)


def send_command(qmp,text):
    for ch in text:
        if ch=='_':
            key_event(qmp,'shift',True)
            try:tap_key(qmp,'minus')
            finally:key_event(qmp,'shift',False)
        else:tap_key(qmp,'spc' if ch==' ' else ch)
    tap_key(qmp,'ret')


def exercise(qmp,read_serial,directory):
    key=lambda name,down:key_event(qmp,name,down)
    tap=lambda name:tap_key(qmp,name)
    console=lambda:toggle_console(qmp)
    command=lambda text:send_command(qmp,text)
    def sample():
        before=len(poses(read_serial()));tap('f11');deadline=time.monotonic()+10
        while time.monotonic()<deadline:
            rows=poses(read_serial())
            if len(rows)>before:return rows[-1]
            time.sleep(.05)
        raise RuntimeError('game did not report connected player state')
    # Timedemo ends in the disconnected console. Load the stock start map,
    # then reopen its console after the map's automatic transition to gameplay.
    before=read_serial().count('player entered the game')
    command('map start');deadline=time.monotonic()+20
    while read_serial().count('player entered the game')<=before:
        if time.monotonic()>=deadline:raise RuntimeError('start map did not finish loading')
        time.sleep(.05)
    console()
    command('sensitivity 1');command('bind f11 viewpos')
    # Query through a gameplay binding: opening the console would disable
    # relative mode and discard queued mouse motion between samples.
    console()
    samples=[sample()]
    key('w',True)
    try:time.sleep(.4)
    finally:key('w',False)
    samples.append(sample())
    for _ in range(2):
        for _ in range(20):
            qmp.call('input-send-event',{'events':[{'type':'rel','data':{'axis':'x','value':200}}]})
            time.sleep(.02)
        time.sleep(.2);samples.append(sample())
    console()
    (directory/'gameplay-samples.json').write_text(json.dumps(samples))
    report=validate(samples)
    (directory/'gameplay-input.json').write_text(json.dumps(report,indent=2))
    command('bind f12 screenshot');command('scr_conspeed 100000')
    console();tap('f12')
    deadline=time.monotonic()+10
    while time.monotonic()<deadline:
        names=re.findall(r'Wrote (vkQuake[^\r\n/]*\.png)',read_serial())
        if names:
            name=names[-1]
            if not re.fullmatch(r'[A-Za-z0-9_.-]+\.png',name):raise ValueError('unsafe screenshot filename')
            (directory/'game-screenshot.json').write_text(json.dumps(dict(filename=name,physical_image_verified=False)))
            break
        time.sleep(.05)
    else:
        # Keep the failed screenshot explicit, but restore console input so the
        # shared runner can quit normally and verify filesystem/GPU retirement.
        (directory/'game-screenshot.json').write_text(json.dumps(dict(error='game did not acknowledge screenshot',physical_image_verified=False)))
    console()
    return report
