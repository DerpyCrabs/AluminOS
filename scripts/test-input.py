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
    if phase == 'final':
        rectangles.append((620, 335, 7, 11, (255, 255, 255)))
    expected = bytearray(width * height * 3)
    for x, y, w, h, rgb in rectangles:
        row = bytes(rgb) * w
        for py in range(y, y + h):
            offset = (py * width + x) * 3
            expected[offset:offset + len(row)] = row
    if pixels != expected:
        i = next(i for i, (a, b) in enumerate(zip(pixels, expected)) if a != b)
        raise ValueError(f'{phase} pixel mismatch at ({i // 3 % width},{i // 3 // width})')


if __name__ == '__main__':
    try:
        verify(Path(sys.argv[1]).read_bytes(), sys.argv[2])
    except (ValueError, OSError) as error:
        sys.exit(str(error))
    print('native input scanout: entire RGB raster verified')
