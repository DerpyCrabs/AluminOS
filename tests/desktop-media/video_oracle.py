#!/usr/bin/env python3
"""Reject black/static video using independent decoded frames and real scanouts.

This checks three ordered color phases, separately from PCM and native lifecycle.
The viewport rectangle is an explicit measured physical output, not guest data.
"""
import argparse
import importlib.util
import json
import sys
from pathlib import Path

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('display_parser', ROOT / 'scripts/test-display.py')
DISPLAY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(DISPLAY)


def samples(pixels, width, positions):
    return [tuple(pixels[(y * width + x) * 3:(y * width + x) * 3 + 3])
            for x, y in positions]


def reference_phases(reference):
    data = reference.read_bytes()
    size = 320 * 180 * 3
    if len(data) != size * 32:
        raise ValueError('expected independent32-frame320x180 RGB decode')
    positions = ((80, 45), (240, 45), (80, 135), (240, 135))
    return [samples(data[index * size:(index + 1) * size], 320, positions)
            for index in (0, 8, 16, 24)]


def qualify(captures, reference, rect=(48, 126, 720, 405)):
    x, y, width, height = rect
    if min(x, y) < 0 or min(width, height) <= 0:
        raise ValueError('invalid physical video rectangle')
    positions = [(x + width * sx // 4, y + height * sy // 4)
                 for sy in (1, 3) for sx in (1, 3)]
    expected = reference_phases(reference)
    observed = []
    for path in captures:
        try:
            w, h, pixels = DISPLAY.parse(path.read_bytes())
        except ValueError:
            continue  # Early firmware modes precede1024x768 output.
        if x + width > w or y + height > h:
            raise ValueError('physical video rectangle outside scanout')
        actual = samples(pixels, w, positions)
        phase = next((phase for phase, colors in enumerate(expected)
                      if all(abs(a - b) <= 24 for value, color in zip(actual, colors)
                             for a, b in zip(value, color))), None)
        if phase is None:
            continue
        if not observed or observed[-1]['phase'] != phase:
            observed.append({'capture': str(path), 'phase': phase})
    phases = [item['phase'] for item in observed]
    if len(phases) < 3 or phases != sorted(set(phases)):
        raise ValueError(f'no ordered moving video: observed phases={phases}')
    return observed


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('guest', type=Path)
    parser.add_argument('reference', type=Path)
    args = parser.parse_args()
    print(json.dumps(qualify(sorted(args.guest.glob('browser-google-*.ppm')),
                             args.reference), indent=2))
