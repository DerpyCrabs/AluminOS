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


def check_wave(path, copies=1):
    if copies not in (1, 2):
        raise ValueError('expected one or two complete sources')
    with wave.open(str(path), 'rb') as sound:
        if (sound.getnchannels(), sound.getsampwidth(), sound.getframerate()) != (2, 2, 44100):
            raise ValueError('expected stereo S16 at 44100Hz')
        samples = array.array('h', sound.readframes(sound.getnframes()))
    if sys.byteorder != 'little':
        samples.byteswap()
    left, right = samples[::2], samples[1::2]
    audible = [(a, b) for a, b in zip(left, right) if abs(a) > 1500]
    # This exact source gives155680 audible frames after48k->44.1k conversion.
    # Wrong source extent, lost start or silence cannot pass for either count.
    if not 152000 * copies <= len(audible) <= 159000 * copies:
        raise ValueError(f'incomplete/extra {copies * 4}-second media: audible={len(audible)}')
    stereo_error = max(abs(a + b) for a, b in audible)
    if stereo_error >= 8:
        raise ValueError('opposite-channel source identity changed')
    crossings = [i for i in range(1, len(left))
                 if (left[i] < 0) != (left[i - 1] < 0)
                 and max(abs(left[i]), abs(left[i - 1])) > 10]
    periods = [b - a for a, b in zip(crossings, crossings[1:]) if b - a < 100]
    if len(periods) < 3450 * copies or not 49 <= statistics.median(periods) <= 51:
        raise ValueError('source frequency/extent differs from the selected440Hz clips')
    return {'frames': len(left), 'audible_frames': len(audible),
            'stereo_error': stereo_error, 'half_period': statistics.median(periods)}


def native_cycles(serial, count):
    pattern = r'AUDIO-CONSUMER (begin worker=(\d+) rate=(\d+) channels=(\d+)|end frames=(\d+) completed=(\d+) nonzero=(\d+))'
    records = list(re.finditer(pattern, serial))
    if (len(records) != count * 2
            or serial.count('AUDIO-CONSUMER begin ') != count
            or serial.count('AUDIO-CONSUMER end ') != count):
        raise ValueError('expected complete ordered native playback cycles')
    worker = None
    ends = []
    for index in range(count):
        begin, end = records[index * 2:index * 2 + 2]
        if begin[2] is None or end[5] is None:
            raise ValueError('native begin/end order differs')
        if int(begin[2]) == 0 or (begin[3], begin[4]) != ('48000', '2'):
            raise ValueError('invalid native worker/format')
        if worker is not None and worker != int(begin[2]):
            raise ValueError('native worker changed within the stream')
        worker = int(begin[2])
        ends.append(tuple(map(int, (end[5], end[6], end[7]))))
    return worker, ends


def verify(serial, requests, path, lifecycle=False):
    worker, ends = native_cycles(serial, 3 if lifecycle else 1)
    if lifecycle:
        partial, full, replay = ends
        if not (0 < partial[0] < 192000 and 0 < partial[2] < 383360):
            raise ValueError('pause did not retire a partial source')
        if not (192000 <= full[0] <= 193440 and full[2] == 383360
                and 192000 <= replay[0] - full[0] <= 193440
                and replay[2] == 766720):
            raise ValueError('resume/replay did not retire two complete sources')
        previous = (0, 0, 0)
        for counters in ends:
            if (counters[0] != counters[1] or counters[0] % 480
                    or counters[2] > counters[0] * 2
                    or any(a <= b for a, b in zip(counters, previous))):
                raise ValueError('invalid cumulative native retirement')
            previous = counters
    elif ends[0] != (192480, 192480, 383360):
        raise ValueError('native callback/device did not retire the entire fixed source')
    position = 0
    for record in ('DERP POST /api/desktop/resolve status=200',
                   'DERP GET /api/audio/metadata/arm-tone.wav status=200',
                   'DERP GET /api/media/arm-tone.wav status=200'):
        position = requests.find(record, position)
        if position < 0:
            raise ValueError(f'missing real host request: {record}')
        position += len(record)
    result = check_wave(path, 2 if lifecycle else 1)
    result['worker'] = worker
    result['cycles'] = len(ends)
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('serial', type=Path)
    parser.add_argument('requests', type=Path)
    parser.add_argument('wav', type=Path)
    parser.add_argument('--lifecycle', action='store_true')
    args = parser.parse_args()
    print(json.dumps(verify(args.serial.read_text(), args.requests.read_text(), args.wav, args.lifecycle), indent=2))


def last_native_cycle(serial):
    offset=serial.rfind('AUDIO-CONSUMER begin ')
    if offset<0:return None
    worker,ends=native_cycles(serial[offset:],1)
    return worker,ends[0]

def native_cycle_delta(worker, counters, baseline):
    previous=baseline[1] if baseline and baseline[0]==worker else (0,0,0)
    delta=tuple(value-old for value,old in zip(counters,previous))
    if any(value<0 for value in delta):raise ValueError('native playback counters regressed')
    return delta
