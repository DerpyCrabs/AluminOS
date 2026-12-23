"""Verify a right turn and counter-turn in three Cyberpunk Wayland captures."""
import json
from pathlib import Path

from PIL import Image, ImageChops, ImageStat


def _client(path):
    path = Path(path)
    try:
        window = json.loads(path.with_suffix('.json').read_text())
        if window['app_id'] != 'cyberpunk2077.exe' or window['visible'] is not True:
            raise RuntimeError(f'No visible Cyberpunk client in {path.name}')
        with Image.open(path) as png:
            scale = png.width / window['output_width']
            x, y, w, h = (round(window['rect'][k] * scale) for k in ('x', 'y', 'width', 'height'))
            if (scale <= 0 or min(x, y) < 0 or w < 320 or h < 180 or
                    x + w > png.width or y + h > png.height):
                raise RuntimeError(f'Invalid Cyberpunk capture geometry in {path.name}')
            # The 720p Wine window has a thin compositor border and title bar.
            box = (x + 3, y + 29, x + w - 3, y + h - 3)
            return box, png.crop(box).convert('L').resize((320, 180))
    except (OSError, KeyError, TypeError, ValueError, ArithmeticError) as exc:
        raise RuntimeError(f'Unreadable Cyberpunk capture {path.name}') from exc


def _shift(a, b):
    # Leave room for the entire search on both sides. Exclude the peripheral
    # HUD and allow a little vertical movement from the idle animation.
    center = a.crop((76, 45, 244, 132))

    def difference(dx, dy):
        tile = b.crop((76 + dx, 45 + dy, 244 + dx, 132 + dy))
        return ImageChops.difference(center, tile)

    best, dx, dy = min((ImageStat.Stat(difference(x, y)).mean[0], x, y)
                       for x in range(-70, 71) for y in range(-3, 4))
    stationary = difference(0, 0)
    fraction = sum(stationary.histogram()[8:]) / (center.width * center.height)
    return dict(dx=dx, dy=dy, aligned_mae=best, stationary_mae=ImageStat.Stat(stationary).mean[0],
                changed_fraction=fraction)


def measure(before, turned, returned):
    """Measure scene displacement in a 320×180 client for +X, then −X input."""
    boxes, images = zip(*map(_client, (before, turned, returned)))
    if len(set(boxes)) != 1:
        raise RuntimeError('Cyberpunk window moved or changed size during the turn')
    a, b, c = images
    turn, reverse, residual = _shift(a, b), _shift(b, c), _shift(a, c)
    result = dict(turn=turn, reverse=reverse, residual=residual)
    # Each movement must align the scene substantially better than leaving
    # it still. A cursor, subtitle, or small blinking prompt is insufficient.
    if (turn['dx'] > -4 or reverse['dx'] < 4 or
            any(m['changed_fraction'] < 0.05 or m['aligned_mae'] >= 0.7 * m['stationary_mae']
                for m in (turn, reverse))):
        raise RuntimeError(f'No matching Cyberpunk turn and counter-turn: {result}')
    if (abs(residual['dx']) > abs(turn['dx']) / 2 or
            residual['stationary_mae'] >= 0.8 * turn['stationary_mae']):
        raise RuntimeError(f'Cyberpunk view did not return toward its starting point: {result}')
    return result
