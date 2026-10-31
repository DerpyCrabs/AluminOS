import importlib.util
from pathlib import Path
import unittest
spec = importlib.util.spec_from_file_location('workspace_oracle', Path(__file__).with_name('oracle.py'))
oracle = importlib.util.module_from_spec(spec); spec.loader.exec_module(oracle)


class Workspace(unittest.TestCase):
    def test_fixed_coordinate_fixture_pins_mode_without_overwriting_custom_preference(self):
        spec = importlib.util.spec_from_file_location('workspace_replay', Path(__file__).resolve().parents[2]/'scripts/test-shell-workspace.py')
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parents[2]/'scripts'))
        try:
            replay = importlib.util.module_from_spec(spec); spec.loader.exec_module(replay)
            original = ['qemu-system-aarch64', '-device', 'virtio-gpu-pci,disable-legacy=on', '-device', 'virtio-tablet-pci']
            selected, device = replay.initial_mode(original)
            self.assertEqual(selected[2], 'virtio-gpu-pci,disable-legacy=on,xres=1024,yres=768')
            self.assertEqual(device, original[2]); self.assertNotIn('xres=', original[2])
            self.assertEqual(replay.initial_mode(selected)[0], selected)
            for invalid in [original+['-device','virtio-gpu-pci'], ['qemu'], ['qemu','-device','virtio-gpu-pci,xres=1920,yres=1080'], ['qemu','-device','virtio-gpu-pci,xres=1024,xres=1024']]:
                with self.assertRaises(ValueError): replay.initial_mode(invalid)
        finally:
            sys.path.pop(0)

    def test_repeated_input_requires_content_change_below_editor_not_caret(self):
        before = (1024, 768, bytes(1024*768*3)); pixels = bytearray(before[2]); bounds = [0, 76, 512, 692]
        for y in range(310, 338): pixels[(y*1024+100)*3:(y*1024+100)*3+3] = b'abc'
        self.assertFalse(oracle.value_changed(before, (1024, 768, pixels), bounds))
        for x in range(64, 88): pixels[((76+462)*1024+x)*3:((76+462)*1024+x)*3+3] = b'abc'
        self.assertTrue(oracle.value_changed(before, (1024, 768, pixels), bounds))
        self.assertFalse(oracle.value_changed(before, before, bounds))
        self.assertFalse(oracle.value_changed(before, (800, 600, pixels), bounds))

    def test_repeated_input_accepts_wrapped_values_but_excludes_viewport_marker(self):
        before = (1024, 768, bytes(1024*768*3)); bounds = [0, 76, 512, 692]
        pixels = bytearray(before[2])
        for x in range(64, 88): pixels[((76+514)*1024+x)*3:((76+514)*1024+x)*3+3] = b'abc'
        self.assertTrue(oracle.value_changed(before, (1024, 768, pixels), bounds), 'wrapped second value line is painted content')
        pixels = bytearray(before[2])
        for x in range(64, 88): pixels[((768-24)*1024+x)*3:((768-24)*1024+x)*3+3] = b'abc'
        self.assertFalse(oracle.value_changed(before, (1024, 768, pixels), bounds), 'bottom viewport marker is not value content')

    def fixture(self, view=1):
        width, height = 240, 200
        pixels = bytearray(b'\xf4\xf4\xfa'*(width*height))
        expected = [0, 76, 120, 124]
        for x, y, rgb in [(80, 100, (100, 160, 60)), (80, 176, (255, 0, 0))]:
            offset = (y*width+x)*3; pixels[offset:offset+3] = bytes(rgb)
        frame = (width, height, pixels)
        def proof(kind, identity, regions):
            value, count = oracle.geometry.shell.fingerprint(pixels, width, height, regions)
            return f'shell-{kind} view={identity} source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions}\n'
        serial = proof('body', view, [(0, 76, 120, 124)]) + proof('overlay', 2, [(0, 0, 240, 40), (0, 40, 120, 36)])
        complete = ('input-dispatch command=ViewResize { window: WindowId(NodeId(3)), width: 120, height: 124 } result=Ok(Completed)\n'
                    if view == 1 else f'Shell viewport view={view} width=120 height=124\n')
        return frame, expected, serial, complete

    def test_primary_requires_current_resize_completion_and_both_responsive_edges(self):
        frame, expected, serial, completion = self.fixture()
        self.assertFalse(oracle.placed(serial, frame, 1, expected, (100, 160, 60)))
        self.assertTrue(oracle.placed(serial+completion, frame, 1, expected, (100, 160, 60), len(serial)))
        self.assertFalse(oracle.placed(completion+serial, frame, 1, expected, (100, 160, 60), len(completion)))
        self.assertFalse(oracle.placed(serial+completion, frame, 1, expected, (180, 0, 0)))
        self.assertFalse(oracle.placed(serial+completion.replace('Completed', 'Busy'), frame, 1, expected, (100, 160, 60)))
        self.assertFalse(oracle.placed(serial+completion.replace('NodeId(3)', 'NodeId(15)'), frame, 1, expected, (100, 160, 60)))
        frame[2][(176*frame[0]+80)*3] = 0
        self.assertFalse(oracle.placed(serial+completion, frame, 1, expected, (100, 160, 60)))

    def test_light_theme_requires_readable_url_glyphs_inside_the_input(self):
        width, height = 1024, 768
        pixels = bytearray(b'\xf5\xf4\xf2'*(width*height))
        frame = (width, height, pixels)
        self.assertFalse(oracle.launcher_text(frame, (26, 24, 22)))
        for x in range(60, 100):
            offset = (398*width+x)*3; pixels[offset:offset+3] = bytes((248, 248, 248))
        self.assertFalse(oracle.launcher_text(frame, (26, 24, 22)), 'stale dark-mode ink is unreadable on the light surface')
        for x in range(60, 100):
            offset = (398*width+x)*3; pixels[offset:offset+3] = bytes((26, 24, 22))
        self.assertTrue(oracle.launcher_text(frame, (26, 24, 22)))
        self.assertFalse(oracle.launcher_text((800, height, pixels), (26, 24, 22)))

    def test_secondary_requires_its_current_page_viewport_and_exact_geometry(self):
        frame, expected, serial, completion = self.fixture(3)
        self.assertTrue(oracle.placed(serial+completion, frame, 3, expected, (100, 160, 60), len(serial)))
        self.assertFalse(oracle.placed(completion+serial, frame, 3, expected, (100, 160, 60), len(completion)))
        self.assertFalse(oracle.placed(serial+completion.replace('view=3', 'view=4'), frame, 3, expected, (100, 160, 60)))
        self.assertFalse(oracle.placed(serial+completion, frame, 3, [1, 76, 120, 124], (100, 160, 60)))
        self.assertFalse(oracle.placed(serial+completion.replace('width=120', 'width=121'), frame, 3, expected, (100, 160, 60)))


if __name__ == '__main__': unittest.main()
