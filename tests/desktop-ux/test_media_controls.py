import unittest
import media_controls

class Controls(unittest.TestCase):
    def frame(self, centers, playing=False):
        width,height=200,100;data=bytearray([24]*(width*height*3))
        for cx,cy in centers:
            for y in range(cy-18,cy+19):
                for x in range(cx-18,cx+19):
                    glyph=(cx-6<=x<=cx-3 or cx+2<=x<=cx+5) and abs(y-cy)<=7 if playing else (cx-5<=x<=cx+7 and abs(y-cy)<=(cx+7-x)*.6)
                    if (x-cx)**2+(y-cy)**2<=18**2 and not glyph:
                        at=(y*width+x)*3;data[at:at+3]=bytes([235]*3)
        return width,height,bytes(data)
    def test_only_one_play_control_within_the_owned_surface_is_actionable(self):
        frame=self.frame([(40,50),(150,50)])
        self.assertEqual(media_controls.play_button(frame,(0,0,100,100)),(40,50))
        with self.assertRaises(ValueError):media_controls.play_button(frame,(0,0,200,100))
        with self.assertRaises(ValueError):media_controls.play_button(self.frame([]),(0,0,200,100))
        with self.assertRaises(ValueError):media_controls.play_button(frame,(-1,0,200,100))

    def test_pause_is_observed_without_toggling_autoplay_off(self):
        frame=self.frame([(40,50)],playing=True)
        self.assertEqual(media_controls.playback_button(frame,(0,0,100,100)),{'point':(40,50),'state':'playing'})
        with self.assertRaises(ValueError):media_controls.play_button(frame,(0,0,100,100))

    def test_antialiased_pause_bars_remain_distinct(self):
        w,h,data=self.frame([(40,50)],playing=True);data=bytearray(data)
        for y in range(43,58):
            for x in range(38,42):
                at=(y*w+x)*3;data[at:at+3]=bytes([170]*3)
        self.assertEqual(media_controls.playback_button((w,h,bytes(data)),(0,0,100,100))['state'],'playing')

if __name__=='__main__':unittest.main()
