#!/usr/bin/env python3
"""Sparse ordered phase/colour proof, not whole-browser or audio acceptance."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import sys
sys.dont_write_bytecode=True
from fallback_reference import FIXTURE,SOURCES

ROOT=Path(__file__).resolve().parents[3]
spec=importlib.util.spec_from_file_location('video_oracle',ROOT/'tests/desktop-media/video_oracle.py')
video=importlib.util.module_from_spec(spec);spec.loader.exec_module(video)

def strict_colours(actual,expected):
    if len(actual)!=4 or len(expected)!=4 or any(len(row)!=3 for row in [*actual,*expected]):
        raise ValueError('four RGB phase samples required')
    error=max(abs(a-b) for colour,reference in zip(actual,expected) for a,b in zip(colour,reference))
    if error>3:raise ValueError(f'phase RGB error exceeds3: {error}')
    return error

def qualify(guest,reference):
    old_path=guest/'cpu-video-replay.json'
    old_digest=None
    if old_path.exists():
        old=json.loads(old_path.read_text())
        assert old['pass'] is False and old['error']=='no ordered moving video: observed phases=[]'
        old_digest=hashlib.sha256(old_path.read_bytes()).hexdigest()
    report=json.loads(reference.with_name('reference.json').read_text())
    assert report['source_policy']==SOURCES and report['input_sha256']==FIXTURE
    assert report['frames']==32 and report['production_code_used'] is False
    assert hashlib.sha256(Path(__file__).with_name('fallback_reference.py').read_bytes()).hexdigest()==report['generator_sha256']
    assert hashlib.sha256(reference.read_bytes()).hexdigest()==report['reference_sha256']
    raw=reference.with_name('decoded.yuv')
    assert hashlib.sha256(raw.read_bytes()).hexdigest()==report['raw_yuv_sha256']
    observed=video.qualify(sorted(guest.glob('browser-google-*.ppm')),reference,(80,476,320,180))
    expected=video.reference_phases(reference)
    for record in observed:
        w,h,pixels=video.DISPLAY.parse(Path(record['capture']).read_bytes())
        actual=video.samples(pixels,w,[(160,521),(320,521),(160,611),(320,611)])
        record['max_rgb_error']=strict_colours(actual,expected[record['phase']])
    return dict(video_presentation=True,scope='ordered phases and four RGB samples per phase',
                observed=observed,reference_sha256=report['reference_sha256'],
                original_rgb_reference_failure_preserved=old_digest is not None,
                original_failure_sha256=old_digest,
                audio_wave_qualified=False,candidate_accepted=False)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('guest',type=Path);parser.add_argument('reference',type=Path)
    args=parser.parse_args();print(json.dumps(qualify(args.guest,args.reference),indent=2))
