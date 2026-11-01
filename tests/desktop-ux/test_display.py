"""Display readiness must prove actual pixels and both native/public extents."""
import unittest
from display import ppm_size,validate_ready,validate_observation,validate_shell_paint
import oracle

def frame(width,height):return f'P6\n{width} {height}\n255\n'.encode()+bytes(width*height*3)
def tags(width,height):return f'output-mode width={width} height={height} viewport=960x604\nShell viewport view=2 width={width} height={height}\n'

class DisplayAdmission(unittest.TestCase):
    def test_shell_paint_requires_latest_matching_overlay(self):
        pixels=frame(8,6);regions=[(0,0,8,6)]
        value,count=oracle.fingerprint(oracle.parse_ppm(pixels),regions)
        proof=f'shell-overlay view=2 source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions}\n'
        result=validate_shell_paint(proof,pixels)
        self.assertEqual(result['shell_overlay_samples'],count)
        self.assertEqual(result['shell_overlay_fingerprint'],f'{value:016x}')
        for serial,ppm in [('',pixels),(proof,pixels[:-1]+b'\xff'),
                (proof+proof.replace(f'{value:016x}','0000000000000000'),pixels),
                (proof.replace('nonuniform=true','nonuniform=false'),pixels),
                (proof.replace('view=2','view=3'),pixels)]:
            with self.subTest(serial=serial),self.assertRaises(ValueError):validate_shell_paint(serial,ppm)
    def test_already_active_initial_extent_uses_current_evidence(self):
        serial=tags(8,6)
        result=validate_observation(serial,frame(8,6),8,6,[8,6],len(serial))
        self.assertEqual(result['observation_scope'],'current-initial-mode')
        for evidence,ppm in [(serial,frame(4,3)),(serial+tags(4,3),frame(8,6)),
                (serial+'output-suspended physical=0x0\n',frame(8,6)),
                ('Shell viewport view=2 width=8 height=6\n',frame(8,6))]:
            with self.subTest(evidence=evidence),self.assertRaises(ValueError):
                validate_observation(evidence,ppm,8,6,[8,6],len(serial))
    def test_complete_scanout_supplies_native_extent_when_diagnostic_was_dropped(self):
        serial='Shell viewport view=2 width=8 height=6\n'
        layout={'id':7,'sequence':30,'output':(8,6)}
        result=validate_observation(serial,frame(8,6),8,6,[4,3],0,layout,20)
        self.assertEqual(result['native_scanout_layout'],7)
        for changed in ({**layout,'sequence':19},{**layout,'output':(4,3)},{**layout,'output':None}):
            with self.subTest(layout=changed),self.assertRaises(ValueError):
                validate_observation(serial,frame(8,6),8,6,[4,3],0,changed,20)
    def test_changed_extent_requires_fresh_native_and_public_evidence(self):
        old=tags(8,6)
        for tail in ('','output-mode width=8 height=6\n','Shell viewport view=2 width=8 height=6\n'):
            with self.subTest(tail=tail),self.assertRaises(ValueError):
                validate_observation(old+tail,frame(8,6),8,6,[4,3],len(old))
        result=validate_observation(old+tags(8,6),frame(8,6),8,6,[4,3],len(old))
        self.assertEqual(result['observation_scope'],'post-request-mode')
    def test_actual_pixels_and_both_independent_extents_are_required(self):
        self.assertTrue(validate_ready(tags(8,6),frame(8,6),8,6)['ready'])
        for serial,ppm in [(tags(8,6),frame(4,3)),(tags(4,3),frame(8,6)),
                ('Shell viewport view=2 width=8 height=6\n',frame(8,6)),
                ('output-mode width=8 height=6\n',frame(8,6)),
                (tags(8,6)+'output-mode width=4 height=3\n',frame(8,6)),
                (tags(8,6)+'Shell viewport view=2 width=4 height=3\n',frame(8,6))]:
            with self.subTest(serial=serial),self.assertRaises(ValueError):validate_ready(serial,ppm,8,6)
    def test_requested_dimensions_do_not_override_the_actual_scanout(self):
        with self.assertRaises(ValueError):validate_ready(tags(1920,1080),frame(1024,768),1920,1080)
    def test_incomplete_or_non_ppm_captures_are_rejected(self):
        for data in (b'',b'P6\n8 6\n255\n',frame(8,6)[:-1],frame(8,6)+b'extra',b'P3\n8 6\n255\n'):
            with self.subTest(length=len(data)),self.assertRaises(ValueError):ppm_size(data)

if __name__=='__main__':unittest.main()
