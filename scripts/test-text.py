#!/usr/bin/env python3
"""Text scanout geometry/ink checks; intentionally NOT a glyph-exact oracle.

Serial proves document contents. These checks prove blank/nonblank phases,
window stacking, bounded text placement, selection/underline/caret and cursor.
Synthetic mock rasters test this checker only, never serve as guest evidence.
"""
import sys
from pathlib import Path

if 'parse' not in globals():
    import runpy
    parse = runpy.run_path(str(Path(__file__).with_name('test-display.py')))['parse']

BG = (24, 28, 38)
TITLE = (60, 86, 140)
SOURCE = (225, 231, 240)
DESTINATION = (238, 241, 246)
INK = (20, 24, 32)
SELECTION = (164, 193, 235)
# Bounded first-line regions within body Images at window-local (0,36).
REGIONS = ((96, 148, 180, 40), (448, 276, 180, 40))
# Fixed pointer raster reference, independent of the guest scene renderer.
ARROW = ['X','XX','XOX','XOOX','XOOOX','XOOOOX','XOOOOOX','XOOOOOOX',
         'XOOOOOOOX','XOOOOOOOOX','XOOOOOOOOOX','XOOOOOOOOOOX','XOOOOOOOOOOOX',
         'XOOOOOOOOOOOOX','XOOOOXXXXXXXXXX','XOOOXOOX','XOOX XOOX','XOX  XOOX',
         'XX    XOOX','X     XOOX','       XOOX','       XOOX','        XX','']


def verify(data, phase):
    width, height, pixels = parse(data)
    if phase not in ('baseline', 'preedit', 'pinyin', 'final'):
        raise ValueError('expected baseline, preedit, pinyin or final')
    expected = bytearray(bytes(BG) * width * height)
    windows = [(96, 112, 520, 360, SOURCE), (448, 240, 420, 300, DESTINATION)]
    if phase in ('preedit', 'pinyin'):
        windows.reverse()
    for x, y, w, h, color in windows:
        for row in range(y, y+h):
            start = (row*width+x)*3
            expected[start:start+w*3] = bytes(TITLE if row < y+36 else color)*w
    cursor = None if phase == 'baseline' else ((160, 180) if phase in ('preedit', 'pinyin') else (700, 310))
    cursor_pixels = set()
    if cursor:
        x, y = cursor
        for dy, row in enumerate(ARROW):
            for dx, cell in enumerate(row):
                if cell not in 'XO': continue
                at=((y+dy)*width+x+dx)*3
                expected[at:at+3]=bytes((0,0,0) if cell=='X' else (255,255,255))
                cursor_pixels.add((x+dx,y+dy))
    regions = [] if phase == 'baseline' else [REGIONS[0]]
    if phase == 'final':
        regions.append(REGIONS[1])
    counts = [dict(ink=0, selection=0, blue=0, black=[]) for _ in regions]
    labels = ((96,196,240,32),(448,324,240,32))
    label_color = (20,100,60) if phase in ('pinyin','final') else (40,80,180)
    label_ink = [0,0]
    for y in range(height):
        for x in range(width):
            i = (y*width+x)*3
            actual = tuple(pixels[i:i+3])
            reference = tuple(expected[i:i+3])
            inside_cursor = (x,y) in cursor_pixels
            region = next((j for j, (rx,ry,rw,rh) in enumerate(regions)
                           if rx <= x < rx+rw and ry <= y < ry+rh), None)
            label = next((j for j,(rx,ry,rw,rh) in enumerate(labels)
                          if rx<=x<rx+rw and ry<=y<ry+rh),None)
            if label is not None and not inside_cursor and region is None:
                if actual != reference:
                    if not all(min(label_color[k],reference[k]) <= actual[k] <= max(label_color[k],reference[k]) for k in range(3)):
                        raise ValueError(f'{phase} wrong mode label at ({x},{y})')
                    if actual == label_color: label_ink[label] += 1
                continue
            if inside_cursor or region is None:
                if actual != reference:
                    raise ValueError(f'{phase} geometry pixel mismatch at ({x},{y})')
                continue
            c = counts[region]
            if actual == reference:
                continue
            if actual == INK:
                c['ink'] += 1
            elif actual == SELECTION and phase == 'final' and region == 0:
                c['selection'] += 1
            elif actual == (0,0,0) and phase == 'final' and region == 1:
                c['black'].append((x,y))
            elif phase in ('preedit','pinyin') and actual[2] > actual[0]+30 and actual[2] > actual[1]+20:
                c['blue'] += 1
            elif not all(INK[k] <= actual[k] <= reference[k] for k in range(3)):
                raise ValueError(f'{phase} unexpected text pixel at ({x},{y}): {actual}')
    for j in ([0] if phase in ('preedit','pinyin') else [0,1]):
        if label_ink[j] < 20: raise ValueError(f'{phase} missing mode label')
    for c in counts:
        if c['ink'] < 30:
            raise ValueError(f'{phase} missing actual foreground ink')
    if phase in ('preedit','pinyin') and counts[0]['blue'] < 4:
        raise ValueError('preedit missing blue underline')
    if phase == 'final':
        if counts[0]['selection'] < 100:
            raise ValueError('final missing source selection')
        points = counts[1]['black']
        if not points:
            raise ValueError('final missing destination caret')
        xs, ys = [p[0] for p in points], [p[1] for p in points]
        if max(xs)-min(xs) != 1 or max(ys)-min(ys) < 15 or len(points) != 2*(max(ys)-min(ys)+1):
            raise ValueError('final caret must be a solid two-pixel-wide line')


if __name__ == '__main__':
    try:
        verify(Path(sys.argv[1]).read_bytes(), sys.argv[2])
    except (ValueError, OSError) as error:
        sys.exit(str(error))
    print('text scanout: exact scene geometry/cursor and bounded text ink/decorations verified; not glyph-exact')
