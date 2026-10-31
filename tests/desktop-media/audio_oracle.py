#!/usr/bin/env python3
"""Scoped real Derp four-second WAV gate; UI/video/lifecycle remain separate."""
import argparse
import array
import json
import re
import statistics
import sys
import wave
from pathlib import Path


def check_wave(path):
    with wave.open(str(path), 'rb') as sound:
        if (sound.getnchannels(), sound.getsampwidth(), sound.getframerate()) != (2, 2, 44100):
            raise ValueError('expected stereo S16 at 44100Hz')
        samples = array.array('h', sound.readframes(sound.getnframes()))
    if sys.byteorder != 'little':
        samples.byteswap()
    left, right = samples[::2], samples[1::2]
    audible = [(a, b) for a, b in zip(left, right) if abs(a) > 1500]
    # This exact source gives155680 audible frames after48k->44.1k conversion.
    # A .5s probe, lost start, silence or repeated full clip cannot pass.
    if not 152000 <= len(audible) <= 159000:
        raise ValueError(f'incomplete/extra four-second media: audible={len(audible)}')
    stereo_error = max(abs(a + b) for a, b in audible)
    if stereo_error >= 8:
        raise ValueError('opposite-channel source identity changed')
    crossings = [i for i in range(1, len(left))
                 if (left[i] < 0) != (left[i - 1] < 0)
                 and max(abs(left[i]), abs(left[i - 1])) > 10]
    periods = [b - a for a, b in zip(crossings, crossings[1:]) if b - a < 100]
    if len(periods) < 3450 or not 49 <= statistics.median(periods) <= 51:
        raise ValueError('source frequency/extent differs from four seconds of440Hz')
    return {'frames': len(left), 'audible_frames': len(audible),
            'stereo_error': stereo_error, 'half_period': statistics.median(periods)}


def verify(serial, requests, path):
    begins = list(re.finditer(r'AUDIO-CONSUMER begin worker=(\d+) rate=(\d+) channels=(\d+)', serial))
    ends = list(re.finditer(r'AUDIO-CONSUMER end frames=(\d+) completed=(\d+) nonzero=(\d+)', serial))
    if (len(begins) != 1 or len(ends) != 1
            or serial.count('AUDIO-CONSUMER begin ') != 1
            or serial.count('AUDIO-CONSUMER end ') != 1):
        raise ValueError('expected exactly one complete native playback cycle')
    begin, end = begins[0], ends[0]
    if int(begin[1]) == 0 or (begin[2], begin[3]) != ('48000', '2') or begin.start() >= end.start():
        raise ValueError('invalid native worker/format/order')
    if tuple(map(int, end.groups())) != (192480, 192480, 383360):
        raise ValueError('native callback/device did not retire the entire fixed source')
    position = 0
    for record in ('DERP POST /api/desktop/resolve status=200',
                   'DERP GET /api/audio/metadata/arm-tone.wav status=200',
                   'DERP GET /api/media/arm-tone.wav status=200'):
        position = requests.find(record, position)
        if position < 0:
            raise ValueError(f'missing real host request: {record}')
        position += len(record)
    result = check_wave(path)
    result['worker'] = int(begin[1])
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('serial', type=Path)
    parser.add_argument('requests', type=Path)
    parser.add_argument('wav', type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.serial.read_text(), args.requests.read_text(), args.wav), indent=2))
