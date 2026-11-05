import importlib.util,sys,unittest
from pathlib import Path
sys.dont_write_bytecode=True
spec=importlib.util.spec_from_file_location('plain_modes',Path(__file__).with_name('mode_oracle.py'));mode=importlib.util.module_from_spec(spec);spec.loader.exec_module(mode)

def evidence():
    width,height=640,480;pixels=bytearray(width*height*3)
    for y in range(height):
        for x in range(width):
            offset=(y*width+x)*3;pixels[offset:offset+3]=bytes((20+(x//16)%4*24,20+(y//16)%4*24,64))
    pixels[(100*width+600)*3:(100*width+600)*3+3]=bytes((100,160,60))
    pixels[(124*width+600)*3:(124*width+600)*3+3]=bytes((17,196,139))
    pixels[(456*width+600)*3:(456*width+600)*3+3]=bytes((255,0,0))
    raster=(width,height,bytes(pixels))
    def proof(kind,view,regions):
        value,count=mode.shell.fingerprint(raster[2],width,height,regions)
        return f'shell-{kind} view={view} source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions!r}\n'
    before='Shell browser document view=3 id=1:9 complete=true url=https://aluminos.test/shell-input\n'
    after='output-mode width=640 height=480 viewport=640x404\nShell viewport view=2 width=640 height=480\nShell viewport view=3 width=640 height=404\nsurface-create view=3 width=720 height=484\n'
    after+=proof('body',3,[(0,76,640,392),(0,468,628,12)])
    after+=proof('overlay',2,[(0,40,640,36),(0,0,640,40)])
    return before,after,raster

class Modes(unittest.TestCase):
    def test_real_viewport_accepts_padded_store(self):
        a,b,f=evidence();self.assertEqual(mode.frame(a,b,f,640,480)['viewport'],[640,404])
    def test_stale_viewport_and_older_body_cannot_qualify(self):
        a,b,f=evidence()
        for bad in (b.replace('view=3 width=640 height=404','view=3 width=720 height=484'),b+'shell-body view=3 source=0000000000000001 output=0000000000000001 samples=128 nonuniform=true regions=[(0, 76, 640, 392), (0, 468, 628, 12)]\n'):
            with self.assertRaises(ValueError):mode.frame(a,bad,f,640,480)
    def test_fresh_overlay_same_document_and_marker_required(self):
        a,b,f=evidence();overlay=b[b.index('shell-overlay'):]
        for before,after in ((a+overlay,b[:b.index('shell-overlay')]),(a,b+'Shell browser document view=3 id=1:10 complete=true url=https://aluminos.test/shell-input\n'),(a,b.replace('nonuniform=true','nonuniform=false'))):
            with self.assertRaises(ValueError):mode.frame(before,after,f,640,480)
        pixels=bytearray(f[2]);pixels[(100*640+600)*3:(100*640+600)*3+3]=b'\xff\xff\xff'
        with self.assertRaises(ValueError):mode.frame(a,b,(640,480,bytes(pixels)),640,480)

if __name__=='__main__':unittest.main()
