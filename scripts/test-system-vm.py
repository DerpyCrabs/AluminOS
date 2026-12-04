import importlib.util
from pathlib import Path
import unittest
import json
import tempfile
import time
from system_interaction import button_center, COLORS, exercise, verify_movie_audio
from runtime_diagnostics import verify_terminal
from system_vm import validate_shutdown, check_guest, primary_browser_ready


def scanout(color=None, bounds=(200, 300, 240, 100)):
    pixels = bytearray(b'\xff' * (1024*768*3))
    if color is not None:
        x, y, width, height = bounds
        for row in range(y, y+height):
            pixels[(row*1024+x)*3:(row*1024+x+width)*3] = bytes(color)*width
    return 1024, 768, bytes(pixels)


class Interaction(unittest.TestCase):
    def test_startup_reports_packaged_shell_navigation_failure(self):
        navigation = 'AluminOS: current-browser title=resource://ladybird/desktop/index.html#output=1\n'
        error = 'AluminOS: current-browser title=Can’t reach ladybird\n'
        opened = 'AluminOS: browser-native primary-browser open status=0\n'
        self.assertFalse(primary_browser_ready(navigation))
        with self.assertRaisesRegex(RuntimeError, 'desktop resource'):
            primary_browser_ready(navigation + error)
        self.assertTrue(primary_browser_ready(navigation + opened + error))

    def test_movie_requires_four_seconds_of_the_stereo_fixture(self):
        import math
        channel = [round(8192 * math.sin(2 * math.pi * 440 * i / 48000)) for i in range(48000)] * 4
        opposite = [-value for value in channel]
        result = verify_movie_audio(channel, opposite)
        self.assertEqual(result['matching_100ms_windows'], 40)
        for left, right in ((channel[:24000], opposite[:24000]), (channel, channel)):
            with self.assertRaises(ValueError):
                verify_movie_audio(left, right)

    def test_negative_boot_requires_exact_reason_and_native_exit_code(self):
        for diagnostic, reason in [
            ('fail', 'AluminOS: deliberate failure requested'),
            ('component-fatal', 'AluminOS: RAM-FS create/write/read/truncate/remove=ok\n'
                                'AluminOS: COMPONENT begin\nAluminOS: COMPONENT FATAL recursive-panic'),
        ]:
            text = f'AluminOS: ABI stack aligned=true\n{reason}\nAluminOS: TEST FAIL\n'
            for arch, status in [('x86_64', 35), ('aarch64', 0)]:
                self.assertEqual(verify_terminal(text, diagnostic, arch, status)['diagnostic'], diagnostic)
                with self.assertRaises(ValueError):
                    verify_terminal(text, "nvidia-inventory", arch, status)
                for bad, code in [(text, 1), (text.replace(reason, ''), status),
                                  (text + 'AluminOS: TEST PASS\n', status)]:
                    with self.assertRaises(ValueError):
                        verify_terminal(bad, diagnostic, arch, code)

    def test_compiler_qualification_requires_real_compile_and_join_in_order(self):
        compiler='AluminOS: MESA compiler=nak sm=86 store-variants=3 qmd-version=3 program-address-bits=49 deterministic=true unwind-drops=1 nil=linear-tiled-mips-copy-recovery gpu-executed=false'
        joined='AluminOS: CXX entry=0 constructors=2 tls=32 thread=1 returned=true'
        verdict='AluminOS: TEST PASS'
        good='\n'.join((compiler,joined,verdict))
        for arch,code in [('aarch64',0),('x86_64',33)]:
            self.assertEqual(verify_terminal(good,'mesa-compiler',arch,code)['guest_exit_status'],code)
            for bad in (good.replace(compiler,''),good.replace('unwind-drops=1','unwind-drops=0'),
                        good+'\n'+joined,'\n'.join((joined,compiler,verdict)),good+'\nAluminOS: TEST FAIL'):
                with self.assertRaises(ValueError):
                    verify_terminal(bad,'mesa-compiler',arch,code)

    def test_filesystem_program_requires_root_and_component_retirement(self):
        clean = 'AluminOS: EXT4 C program owner=stopped mount=clean'
        joined = 'AluminOS: CXX entry=0 constructors=2 tls=32 thread=3 returned=true'
        verdict = 'AluminOS: TEST PASS'
        good = '\n'.join((clean, joined, verdict))
        for mode in ('cxx-ext4', 'git-ext4', 'profile-ext4'):
            for arch, status in (('aarch64', 0), ('x86_64', 33)):
                self.assertEqual(verify_terminal(good, mode, arch, status)['diagnostic'],mode)
                for bad in (good.replace(clean,''), good.replace(joined,''), good+'\n'+clean,
                            '\n'.join((joined,clean,verdict)), good+'\nAluminOS: TEST FAIL'):
                    with self.assertRaises(ValueError): verify_terminal(bad,mode,arch,status)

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
        for failure in ('UNEXPECTED ERROR: Invalid argument (EINVAL) at component.cpp:50', 'VERIFICATION FAILED: reserve == 0', 'AluminOS: TEST FAIL', 'PANIC', 'panicked at kernel/src/example.rs:12:3:', 'AluminOS: kernel panic at example.rs:2:3: failure'):
            with self.assertRaisesRegex(RuntimeError, 'guest failure'):
                check_guest('shell-start status=0\n'+failure)
        check_guest('shell-start status=0')
        check_guest('AluminOS: SMP-WORKER-PANIC PASS home=2 caught=1 drops=1 peer=1-progress terminal=returned-to-pthread joins=4\n')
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
