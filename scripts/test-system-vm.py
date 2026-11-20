import importlib.util
from pathlib import Path
import unittest
import json
import tempfile
import time
from system_interaction import button_center, COLORS, exercise
from system_vm import validate_shutdown, check_guest


def scanout(color=None, bounds=(200, 300, 240, 100)):
    pixels = bytearray(b'\xff' * (1024*768*3))
    if color is not None:
        x, y, width, height = bounds
        for row in range(y, y+height):
            pixels[(row*1024+x)*3:(row*1024+x+width)*3] = bytes(color)*width
    return 1024, 768, bytes(pixels)


class Interaction(unittest.TestCase):
    def test_interaction_requires_pointer_then_keyboard_and_authenticated_result(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            (directory/'https').mkdir()
            nonce = 'a'*32
            calls = []
            class Qmp:
                def call(self, command, arguments):
                    calls.append((command, arguments))
                    if len(calls) == 5:
                        (directory/'https/system-runner-result.json').write_text(json.dumps(dict(nonce=nonce, clicks=2)))
            result = exercise(Qmp(), lambda: scanout(COLORS[0 if len(calls)==0 else 1 if len(calls)==3 else 2]), directory,
                              nonce, time.monotonic()+5)
            self.assertTrue(result['verified'])
            self.assertEqual([call[0] for call in calls], ['input-send-event']*5)
            pointer = calls[0][1]['events']
            self.assertEqual([event['type'] for event in pointer], ['abs', 'abs'])
            self.assertEqual([calls[i][1]['events'][0]['data']['down'] for i in (1,2)], [True, False])
            keyboard = calls[3][1]['events'] + calls[4][1]['events']
            self.assertEqual([event['data']['key']['data'] for event in keyboard], ['spc', 'spc'])
            self.assertEqual(len(list(directory.glob('interaction-*.ppm'))), 3)

    def test_requires_actual_colored_area_and_tracks_moved_window(self):
        for color in COLORS:
            image = scanout()
            with self.assertRaises(ValueError): button_center(image, color)
            image = scanout(color)
            self.assertEqual(button_center(image, color), (320, 350))
            for other in set(COLORS)-{color}:
                with self.assertRaises(ValueError): button_center(image, other)

    def test_tiny_or_scattered_pixels_do_not_prove_a_button(self):
        image = scanout()
        image = scanout(COLORS[0], (0, 0, 20, 20))
        with self.assertRaises(ValueError): button_center(image, COLORS[0])

    def test_guest_failures_stop_interaction_without_waiting_for_deadline(self):
        for failure in ('VERIFICATION FAILED: reserve == 0', 'AluminOS: TEST FAIL', 'PANIC', 'panicked at kernel/src/example.rs:12:3:', 'AluminOS: kernel panic at example.rs:2:3: failure'):
            with self.assertRaisesRegex(RuntimeError, 'guest failure'):
                check_guest('shell-start status=0\n'+failure)
        check_guest('shell-start status=0')
        for codes in ((0, None), (None, 1)):
            with self.assertRaises(RuntimeError): check_guest('', *codes)

    def test_shutdown_requires_every_ordered_stage_and_no_failure(self):
        stages = ['system-shutdown requested', 'shutdown-producers joined',
                  'shutdown-http retired', 'shutdown-children joined',
                  'shutdown-finalizers completed',
                  'ext4-shutdown completed handles=0 requests=0 dirty=0 device-writes=2 flushes=1',
                  'system-shutdown completed']
        lines = ['AluminOS: browser-native '+stage for stage in stages]
        validate_shutdown('\n'.join(lines))
        for index in range(len(lines)):
            with self.assertRaises(ValueError): validate_shutdown('\n'.join(lines[:index]+lines[index+1:]))
        with self.assertRaises(ValueError): validate_shutdown('\n'.join(reversed(lines)))
        for failure in ('AluminOS: TEST FAIL', 'panicked at kernel/src/example.rs:12:3:'):
            with self.assertRaises(ValueError): validate_shutdown('\n'.join(lines+[failure]))


if __name__ == '__main__': unittest.main()
