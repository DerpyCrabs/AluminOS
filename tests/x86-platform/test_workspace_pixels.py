import importlib.util
from pathlib import Path
import unittest
import sys

CAPTURE=None
if '--glyph-capture' in sys.argv:
    index=sys.argv.index('--glyph-capture');CAPTURE=Path(sys.argv[index+1]);del sys.argv[index:index+2]
spec=importlib.util.spec_from_file_location('pixels',Path(__file__).with_name('workspace_pixels.py'))
pixels=importlib.util.module_from_spec(spec);spec.loader.exec_module(pixels)

def frame(color=(40,40,40)):
    return (1024,768,bytearray(bytes(color)*(1024*768)))
def put(f,x,y,color):f[2][(y*1024+x)*3:(y*1024+x)*3+3]=bytes(color)
def actions(runs):
    f=frame()
    for left,right in runs:
        for y in range(6,33):
            for x in range(left,right):put(f,x,y,(92,92,92) if y in (6,32) or x in (left,right-1) else (56,56,56))
    return f

class Raster(unittest.TestCase):
    def test_action_geometry_and_ambiguous_enclosures(self):
        for runs in ([(599,663),(681,793),(799,926)],[(640,704),(722,810),(816,930)]):
            f=actions(runs);self.assertEqual(pixels.default_dark_actions(f)['server'],((runs[0][0]+runs[0][1]-1)//2,20))
        f=actions([(599,663),(681,793),(799,926)])
        for y in range(6,33):
            for x in range(799,926):
                if y in (6,32) or x in (799,925):put(f,x,y,(69,69,69))
        self.assertIsNone(pixels.default_dark_actions(f)['restore'])
        for mutate in ('missing','fourth','gap','palette'):
            f=actions([(599,663),(681,793),(799,926)])
            if mutate=='missing':put(f,599,20,(40,40,40))
            if mutate=='fourth':put(f,510,6,(92,92,92))
            if mutate=='gap':put(f,670,6,(92,92,92))
            if mutate=='palette':put(f,1000,10,(41,37,36))
            with self.assertRaises(ValueError):pixels.default_dark_actions(f)

    def test_antialias_blank_wrong_ink_and_wrong_palette(self):
        ink=(245,240,235);bg=(28,25,23)
        f=frame(bg)
        self.assertFalse(pixels.launcher_text(f,ink,bg))
        for y in range(390,393):
            for x in range(50,58):put(f,x,y,(236,231,226))
        self.assertTrue(pixels.launcher_text(f,ink,bg))
        self.assertFalse(pixels.launcher_text(f,(26,24,22),(250,250,249)))
        self.assertFalse(pixels.launcher_text(f,(232,232,248),(25,25,40)))
        for y in range(390,393):
            for x in range(50,58):put(f,x,y,(26,24,22))
        self.assertFalse(pixels.launcher_text(f,ink,bg))
        for color in ((80,79,77),(236,208,226)):
            for y in range(390,393):
                for x in range(50,58):put(f,x,y,color)
            self.assertFalse(pixels.launcher_text(f,ink,bg))

    @unittest.skipUnless(CAPTURE,'pass --glyph-capture retained caffeine-dark PPM')
    def test_actual_capture_and_blank_old_light_mutations(self):
        parts=CAPTURE.read_bytes().split(b'\n',3)
        self.assertEqual(parts[:3],[b'P6',b'1024 768',b'255'])
        actual=(1024,768,bytearray(parts[3]));ink=(245,240,235);bg=(28,25,23)
        self.assertTrue(pixels.launcher_text(actual,ink,bg))
        self.assertFalse(pixels.launcher_text(actual,(232,232,248),(26,26,42)))
        # Preserve all glyph pixels while swapping only actual palette background.
        swapped=(1024,768,bytearray(actual[2]))
        for y in range(386,410):
            for x in range(50,275):
                offset=(y*1024+x)*3
                if tuple(actual[2][offset:offset+3])==bg:put(swapped,x,y,(248,247,244))
        self.assertFalse(pixels.launcher_text(swapped,ink,bg))
        for mutation in ('blank','old-light'):
            changed=(1024,768,bytearray(actual[2]))
            for y in range(386,410):
                for x in range(50,275):
                    offset=(y*1024+x)*3;value=tuple(actual[2][offset:offset+3])
                    put(changed,x,y,bg if mutation=='blank' or value==bg else (26,24,22))
            self.assertFalse(pixels.launcher_text(changed,ink,bg))

if __name__=='__main__':unittest.main()
