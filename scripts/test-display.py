#!/usr/bin/env python3
"""Check a QEMU P6 screendump against the independently specified final scene."""
import sys
from pathlib import Path

SAMPLES = ((0, 0, (24, 28, 38)), (120, 124, (60, 86, 140)),
           (120, 180, (225, 231, 240)), (460, 252, (74, 114, 92)),
           (480, 300, (238, 241, 246)), (420, 220, (225, 231, 240)),
           (900, 700, (24, 28, 38)))


def parse(data):
    cursor = 0
    def token():
        nonlocal cursor
        while cursor < len(data):
            if data[cursor] in b' \t\r\n':
                cursor += 1
            elif data[cursor] == ord('#'):
                end = data.find(b'\n', cursor)
                if end < 0:
                    raise ValueError('unterminated PPM comment')
                cursor = end + 1
            else:
                break
        start = cursor
        while cursor < len(data) and data[cursor] not in b' \t\r\n#':
            cursor += 1
        if start == cursor:
            raise ValueError('missing PPM token')
        return data[start:cursor]
    if token() != b'P6':
        raise ValueError('expected binary P6')
    numbers = [token() for _ in range(3)]
    if any(not number.isdigit() for number in numbers):
        raise ValueError('invalid PPM dimensions/channels')
    width, height, maximum = map(int, numbers)
    if (width, height, maximum) != (1024, 768, 255):
        raise ValueError('expected 1024x768 RGB8')
    # Consume exactly the header delimiter; pixel bytes may themselves be whitespace.
    if cursor >= len(data) or data[cursor] not in b' \t\r\n':
        raise ValueError('missing PPM raster delimiter')
    cursor += 1
    pixels = data[cursor:]
    if len(pixels) != width * height * 3:
        raise ValueError('truncated or oversized PPM raster')
    return width, height, pixels


def pixel(width, height, pixels, x, y):
    if not (0 <= x < width and 0 <= y < height):
        raise ValueError('sample outside image')
    offset = (y * width + x) * 3
    if offset + 3 > len(pixels):
        raise ValueError('sample outside raster')
    return tuple(pixels[offset:offset + 3])


def verify(data):
    width, height, pixels = parse(data)
    for x, y, expected in SAMPLES:
        actual = pixel(width, height, pixels, x, y)
        if actual != expected:
            raise ValueError(f'pixel ({x},{y}): expected {expected}, got {actual}')


if __name__ == '__main__':
    try:
        verify(Path(sys.argv[1]).read_bytes())
    except (ValueError, OSError) as error:
        sys.exit(str(error))
    print('final QEMU scanout: 1024x768, seven exact RGB samples verified')
