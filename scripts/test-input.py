#!/usr/bin/env python3
"""Independent whole-raster oracle for native input; fixtures are not guest proof."""
import sys
from pathlib import Path

# The runner embeds test-display.py under a non-main namespace so both checkers
# use exactly the same strict P6 parser. Standalone use loads the adjacent file.
if 'parse' not in globals():
    import runpy
    parse = runpy.run_path(str(Path(__file__).with_name('test-display.py')))['parse']


def verify(data, phase):
    width, height, pixels = parse(data)
    if phase not in ('baseline', 'final'):
        raise ValueError('expected baseline or final')
    top_x, top_y = (448, 240) if phase == 'baseline' else (568, 320)
    top_w, top_h = (420, 300) if phase == 'baseline' else (300, 220)
    # Rectangle order is independent of the guest renderer: background, first,
    # second, cursor. Verify edges, exposed old bounds, overlap, and cursor size.
    rectangles = [(0, 0, 1024, 768, (24, 28, 38)),
                  (96, 112, 520, 360, (225, 231, 240)),
                  (96, 112, 520, 36, (60, 86, 140)),
                  (top_x, top_y, top_w, top_h, (238, 241, 246)),
                  (top_x, top_y, top_w, 36, (60, 86, 140)),
                  (top_x + top_w - 10, top_y + top_h - 10, 8, 8, (60, 86, 140))]
    expected = bytearray(width * height * 3)
    for x, y, w, h, rgb in rectangles:
        row = bytes(rgb) * w
        for py in range(y, y + h):
            offset = (py * width + x) * 3
            expected[offset:offset + len(row)] = row
    if phase == 'final':
        # The pointer is an outlined arrow with transparent corners. Preserve
        # exact whole-scene comparison outside its bounded16x24 extent.
        actual=[]
        for y in range(335,359):
            for x in range(620,636):
                at=(y*width+x)*3
                actual.append(pixels[at:at+3])
                expected[at:at+3]=pixels[at:at+3]
        if actual[0]!=bytes((0,0,0)) or actual.count(bytes((0,0,0)))<12 or actual.count(bytes((255,255,255)))<12:
            raise ValueError('outlined pointer absent')
        if any(actual[x] != bytes((60,86,140)) for x in range(1,16)):
            raise ValueError('pointer transparent top edge damaged underlying title')
        corner=(358*width+635)*3
        if pixels[corner:corner+3] != bytes((238,241,246)):
            raise ValueError('pointer transparent corner damaged underlying window')
    if pixels != expected:
        i = next(i for i, (a, b) in enumerate(zip(pixels, expected)) if a != b)
        raise ValueError(f'{phase} pixel mismatch at ({i // 3 % width},{i // 3 // width})')


if __name__ == '__main__':
    try:
        verify(Path(sys.argv[1]).read_bytes(), sys.argv[2])
    except (ValueError, OSError) as error:
        sys.exit(str(error))
    print('native input scanout: entire RGB raster verified')
