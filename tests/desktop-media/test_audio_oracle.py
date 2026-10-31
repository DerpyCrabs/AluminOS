#!/usr/bin/env python3
"""Extent/identity/real-request negative controls; actual guest replay is separate."""
import array
import math
import sys
import time
import unittest
import wave
from pathlib import Path
sys.dont_write_bytecode = True
from audio_oracle import verify

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / 'target/desktop-media-oracle-tests' / str(time.time_ns())
SERIAL = ('AUDIO-CONSUMER begin worker=7 rate=48000 channels=2\n'
          'AUDIO-CONSUMER end frames=192480 completed=192480 nonzero=383360\n')
REQUESTS = ('DERP POST /api/desktop/resolve status=200\n'
            'DERP GET /api/audio/metadata/arm-tone.wav status=200\n'
            'DERP GET /api/media/arm-tone.wav status=200\n')


def sound(name, seconds=4, frequency=440, opposite=True, rate=44100):
    path = OUTPUT / (name + '.wav')
    samples = array.array('h')
    for frame in range(round(rate * seconds)):
        value = round(8192 * math.sin(2 * math.pi * frequency * frame / rate))
        samples.extend((value, -value if opposite else value))
    if sys.byteorder != 'little':
        samples.byteswap()
    with wave.open(str(path), 'wb') as sink:
        sink.setnchannels(2); sink.setsampwidth(2); sink.setframerate(rate)
        sink.writeframes(samples.tobytes())
    return path


class Controls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        OUTPUT.mkdir(parents=True, exist_ok=True)
        cls.full = sound('full')

    def test_full_source(self):
        self.assertGreater(verify(SERIAL, REQUESTS, self.full)['audible_frames'], 152000)

    def test_wave_identity_and_extent(self):
        for name, options in (('short-probe', {'seconds': .5}),
                              ('lost-start', {'seconds': 3.5}),
                              ('extra-clip', {'seconds': 4.5}),
                              ('wrong-tone', {'frequency': 1000}),
                              ('same-channel', {'opposite': False}),
                              ('silence', {'frequency': 0}),
                              ('wrong-rate', {'rate': 48000})):
            with self.subTest(name=name), self.assertRaises(ValueError):
                verify(SERIAL, REQUESTS, sound(name, **options))

    def test_native_admission_retirement(self):
        for wrong in (SERIAL.replace('worker=7', 'worker=0'),
                      SERIAL.replace('rate=48000', 'rate=44100'),
                      SERIAL.replace('channels=2', 'channels=1'),
                      SERIAL.replace('completed=192480', 'completed=192000'),
                      SERIAL.replace('nonzero=383360', 'nonzero=47920'),
                      '\n'.join(reversed(SERIAL.splitlines())), SERIAL + SERIAL,
                      SERIAL + 'AUDIO-CONSUMER begin rate=48000 channels=2', ''):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                verify(wrong, REQUESTS, self.full)

    def test_real_requests(self):
        for requests in ('', REQUESTS.replace('arm-tone.wav', 'native-tone.wav'),
                         REQUESTS.replace('status=200', 'status=500'),
                         '\n'.join(reversed(REQUESTS.splitlines()))):
            with self.subTest(requests=requests), self.assertRaises(ValueError):
                verify(SERIAL, requests, self.full)


LIFECYCLE = ('AUDIO-CONSUMER begin worker=7 rate=48000 channels=2\n'
             'AUDIO-CONSUMER end frames=38880 completed=38880 nonzero=77630\n'
             'AUDIO-CONSUMER begin worker=7 rate=48000 channels=2\n'
             'AUDIO-CONSUMER end frames=192000 completed=192000 nonzero=383360\n'
             'AUDIO-CONSUMER begin worker=7 rate=48000 channels=2\n'
             'AUDIO-CONSUMER end frames=384480 completed=384480 nonzero=766720\n')


class LifecycleControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        OUTPUT.mkdir(parents=True, exist_ok=True)
        cls.full = sound('two-full', seconds=8)

    def test_two_complete_sources(self):
        self.assertEqual(verify(LIFECYCLE, REQUESTS, self.full, True)['cycles'], 3)

    def test_single_or_lost_source(self):
        for seconds in (4, 7.5, 8.5):
            with self.subTest(seconds=seconds), self.assertRaises(ValueError):
                verify(LIFECYCLE, REQUESTS, sound(str(seconds), seconds=seconds), True)

    def test_order_identity_and_retirement(self):
        lines = LIFECYCLE.splitlines()
        for wrong in ('\n'.join(lines[2:4] + lines[:2] + lines[4:]),
                      '\n'.join([lines[0], lines[2], lines[1], *lines[3:]]),
                      LIFECYCLE.replace('worker=7', 'worker=8', 1),
                      LIFECYCLE.replace('worker=7', 'worker=0', 1),
                      LIFECYCLE.replace('rate=48000', 'rate=44100', 1),
                      LIFECYCLE.replace('completed=192000', 'completed=191520'),
                      LIFECYCLE.replace('nonzero=766720', 'nonzero=383360'),
                      LIFECYCLE.replace('frames=38880 completed=38880 nonzero=77630',
                                        'frames=192480 completed=192480 nonzero=383360'),
                      LIFECYCLE + lines[0]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                verify(wrong, REQUESTS, self.full, True)


if __name__ == '__main__':
    unittest.main()
