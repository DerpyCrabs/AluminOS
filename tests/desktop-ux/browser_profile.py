"""Persistent profile qualification through ordinary navigation and system shutdown."""
import json
import re
import time
from browser_animation import navigate
from gpu_samples import final_snapshot_descriptor, capture_arguments, verify_snapshot
import ext4_profile


def shutdown_events():
    keys=('ctrl','alt','delete')
    return [{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}
            for down, group in [(True,keys),(False,reversed(keys))] for key in group]


def validate_shutdown(serial):
    lines=serial.splitlines()
    def one(predicate):
        rows=[i for i,line in enumerate(lines) if predicate(line)]
        if len(rows)!=1:raise ValueError('missing or duplicate orderly shutdown evidence')
        return rows[0]
    requested=one(lambda s:s=='AluminOS: browser-native system-shutdown requested')
    gpu=one(lambda s:bool(re.fullmatch(r'AluminOS: browser-native gpu-compositor stopped buffers=\d+ bytes=\d+ pending=0',s)))
    disk=one(lambda s:bool(re.fullmatch(r'AluminOS: browser-native ext4-shutdown completed handles=0 requests=0 dirty=0 device-writes=\d+ flushes=\d+',s)))
    completed=one(lambda s:s=='AluminOS: browser-native system-shutdown completed')
    if not requested<gpu<disk<completed:raise ValueError('invalid producer/device shutdown order')
    return dict(verified=True,scope='Browser producers closed, GPU retired, ext4 owner joined and clean device released before host VM stop')


def shutdown(qmp, trace, directory, limit):
    """Exercise the ordinary system command; no special kernel or boot timer."""
    qmp.call('input-send-event', {'events': shutdown_events()})
    deadline = min(limit, time.monotonic() + 25)
    while True:
        serial = (directory/'serial.log').read_text()
        if 'AluminOS: browser-native system-shutdown completed' in serial.splitlines():
            return validate_shutdown(serial)
        if time.monotonic() >= deadline:
            raise ValueError('orderly system shutdown did not complete')
        trace.collect()
        time.sleep(.02)


def verify_pixels(data,descriptor,bounds):
    x,y,w,h=bounds
    if descriptor['format']!='BGRA8' or len(data)!=descriptor['bytes'] or w<80 or h<80:
        raise ValueError('invalid profile snapshot')
    if x<0 or y<0 or x+w>descriptor['width'] or y+h>descriptor['height']:
        raise ValueError('profile window outside captured output')
    points=[]
    for fy in (50,65,80):
        for fx in (25,50,75):
            px=x+w*fx//100;py=y+36+(h-36)*fy//100
            offset=py*descriptor['pitch']+px*4
            if data[offset:offset+4]!=bytes((0x40,0x80,0,0xff)):
                raise ValueError('profile success page absent from completed GPU scanout')
            points.append((px,py))
    return dict(verified=True,points=points,expected_bgra=[0x40,0x80,0,0xff])


def run(qmp,trace,directory,nonce,phase,interaction,limit):
    ext4_profile.identity(nonce,phase)
    result=directory/'https/ext4-profile-result.json'
    # The preceding scanout oracle paused QEMU for an immutable capture.
    qmp.call('cont')
    navigate(qmp,trace.collect,url='https://aluminos.test/ext4-profile')
    deadline=min(limit,time.monotonic()+(50 if phase=='write' else 20))
    while not result.exists():
        if time.monotonic()>=deadline:raise ValueError('persistent profile page did not complete: '+phase)
        trace.collect();time.sleep(.02)
    ext4_profile.verify_result(result,nonce,phase)
    lifecycle=shutdown(qmp,trace,directory,limit)
    trace.collect()
    serial=(directory/'serial.log').read_text()
    descriptor=final_snapshot_descriptor(serial,trace.events)
    snapshot=directory/'profile-final-scanout.bin'
    qmp.call('memsave',capture_arguments(descriptor,str(snapshot.resolve())))
    pixels=snapshot.read_bytes();verify_snapshot(pixels,descriptor)
    record=dict(phase=phase,nonce=nonce,lifecycle=lifecycle,
                pixels=verify_pixels(pixels,descriptor,interaction['bounds']),snapshot=descriptor)
    (directory/'browser-profile.json').write_text(json.dumps(record,indent=2))
    return record
