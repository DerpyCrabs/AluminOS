import json
from pathlib import Path
import unittest
from oracle import address_a,browser_order,retry


def body():
    return '\n'.join(['Shell input adopted view=3 token=75 key=66 label=98 down=1','output-mode width=640 height=480 viewport=640x404',
                      'Shell input completed view=3 token=75 status=0','Shell viewport view=3 width=640 height=404'])+'\n'

def ui():
    return '\n'.join(['Shell input adopted view=2 token=81 key=65 label=97 down=1','Shell resize-busy view=2 width=800 height=600',
                      'Shell input completed view=2 token=81 status=0','Shell viewport view=2 width=800 height=600'])+'\n'

class Inflight(unittest.TestCase):
    def test_browser_requires_mode_during_pending_key_then_ack_before_viewport(self):
        self.assertTrue(browser_order(body(),75))
        for text in (body().replace('token=75','token=750'),body().replace('height=404','height=4040'),body()+body().splitlines()[2]+'\n',
                     '\n'.join([body().splitlines()[0],body().splitlines()[2],body().splitlines()[1],body().splitlines()[3]])):
            with self.subTest(text=text):self.assertFalse(browser_order(text,75))

    def test_ui_requires_busy_pending_identity_then_successful_ack_and_resize(self):
        self.assertEqual(retry(ui(),2,800,600)['token'],81)
        for text in (ui().replace('view=2','view=20'),ui().replace('height=600','height=6000'),ui().replace('token=81 status=0','token=82 status=0'),
                     ui().replace('status=0','status=13'),ui().replace('Shell viewport','missing viewport'),
                     ui().splitlines()[2]+'\n'+ui(),ui()+ui().splitlines()[2]+'\n',
                     '\n'.join([ui().splitlines()[0],ui().splitlines()[2],ui().splitlines()[1],ui().splitlines()[3]])):
            with self.subTest(text=text):self.assertIsNone(retry(text,2,800,600))

    def test_consumed_a_glyph_rejects_blank_mutation_and_wrong_geometry(self):
        directory=Path(__file__).with_name('fixtures')
        for target,name in [('aarch64','address-a'),('x86_64','address-a-x86')]:
            spec=json.loads((directory/(name+'.json')).read_text())
            x,y,w,h=(spec[key] for key in ('x','y','width','height'));tile=(directory/(name+'.rgb8')).read_bytes()
            data=bytearray(800*600*3)
            for row in range(h):data[((y+row)*800+x)*3:((y+row)*800+x+w)*3]=tile[row*w*3:(row+1)*w*3]
            self.assertTrue(address_a((800,600,data),target))
            data[(y*800+x)*3]^=1;self.assertFalse(address_a((800,600,data),target))
            self.assertFalse(address_a((800,600,b'\xff'*(800*600*3)),target))
            self.assertFalse(address_a((10,10,b'\0'*300),target))
        with self.assertRaises(ValueError):address_a((10,10,b'\0'*300),'all')

if __name__=='__main__':unittest.main()
