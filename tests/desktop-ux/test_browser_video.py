import unittest
from browser_video import MARKS,validate,verify_final_pixels

class VideoTests(unittest.TestCase):
    def events(self):
        rows=[]
        for name in ('ready','playing','progress','ended'):
            rows.append(dict(kind='user-mark',view=1,operation=MARKS[name],sequence=len(rows)+1))
            rows.append(dict(kind='content-presented',view=1,sequence=len(rows)+1))
        return rows
    def test_requires_real_ordered_media_progress_and_publications(self):
        events=self.events();self.assertEqual(validate(events)['publications'],2)
        for bad in (events[2:],events+events[:1],events+[dict(kind='user-mark',view=1,operation=MARKS['error'],sequence=9)],
                    [e for e in events if e['kind']=='user-mark']):
            with self.assertRaises(ValueError):validate(bad)
        events[0]['sequence']=99
        with self.assertRaises(ValueError):validate(events)
    def test_pixels_require_decoded_final_quadrants(self):
        width,height=400,350;data=bytearray(width*height*4)
        descriptor=dict(format='BGRA8',bytes=len(data),width=width,height=height,pitch=width*4)
        interaction=dict(bounds=(0,0,width,height),extent=(width,height))
        for (dx,dy),rgb in zip(((40,30),(240,30),(40,150),(240,150)),((224,208,32),(224,32,32),(32,208,32),(32,32,224))):
            offset=(116+dy)*width*4+(24+dx)*4;data[offset:offset+4]=bytes((*reversed(rgb),255))
        self.assertTrue(verify_final_pixels(data,descriptor,interaction)['verified'])
        data[(116+30)*width*4+(24+40)*4]=255
        with self.assertRaises(ValueError):verify_final_pixels(data,descriptor,interaction)

if __name__=='__main__':unittest.main()
