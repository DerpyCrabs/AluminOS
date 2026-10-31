"""Current native geometry, completion and responsive pixels for workspace gates."""
import importlib.util
from pathlib import Path
import re
import sys
sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('workspace_geometry', ROOT/'tests/shell-replay/mode_oracle.py')
geometry = importlib.util.module_from_spec(spec); spec.loader.exec_module(geometry)


def placed(serial, frame, view, expected, color, resize_start=0):
    actual = geometry.content(serial, frame, view)
    if actual != list(expected):
        return False
    x, y, width, height = actual
    fresh = serial[resize_start:]
    if view == 1:
        # The legacy primary has no Shell viewport diagnostic. The actual
        # completed owner resize and both responsive CSS edges prove its Page.
        completed = re.search(rf'ViewResize .*NodeId\(3\).*width: {width}, height: {height}.*result=Ok\(Completed\)', fresh)
    else:
        sizes = re.findall(rf'Shell viewport view={view} width=(\d+) height=(\d+)(?=\s|$)', fresh)
        completed = sizes and tuple(map(int, sizes[-1])) == (width, height)
    def pixel(px, py, rgb):
        offset = (py*frame[0]+px)*3
        return tuple(frame[2][offset:offset+3]) == rgb
    return bool(completed and pixel(x+width-40, y+24, color)
                and pixel(x+width-40, y+height-24, (255, 0, 0)))


def launcher_text(frame, foreground):
    """Readable launcher URL glyphs, excluding its border and nearby labels."""
    width, height, pixels = frame
    if width != 1024 or height != 768 or len(pixels) != width*height*3:
        return False
    return sum(tuple(pixels[(y*width+x)*3:(y*width+x)*3+3]) == foreground
               for y in range(386, 410) for x in range(50, 275)) >= 24


def value_changed(before, after, bounds):
    """Require painted #values text changes below the editor, excluding its caret."""
    if before[:2] != after[:2] or len(before[2]) != len(after[2]):
        return False
    width, height = after[:2]
    x, y, w, h = bounds
    left, right = x+32, min(x+w-24, width)
    # Long repeated values wrap below the Source label at narrow tile widths.
    # Include the values block's next lines, still below editors and above the
    # viewport's bottom marker; a caret in the editor is never admission proof.
    top, bottom = y+452, min(y+560, y+h-48, height)
    if left < 0 or top < 0 or left >= right or top >= bottom:
        return False
    return sum(before[2][(py*width+px)*3:(py*width+px)*3+3] != after[2][(py*width+px)*3:(py*width+px)*3+3]
               for py in range(top, bottom) for px in range(left, right)) >= 12
