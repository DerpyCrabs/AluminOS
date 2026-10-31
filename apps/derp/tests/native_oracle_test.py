"""Reject wrong-view readiness and repeated-request substitutes for a module graph."""
import sys
sys.dont_write_bytecode = True
import importlib.util
from pathlib import Path
import unittest
import zlib

spec = importlib.util.spec_from_file_location('native_oracle', Path(__file__).resolve().parents[1] / 'native_oracle.py')
oracle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oracle)

def modules(count=10):
    return ''.join(f'DERP GET /assets/module-{i}.js status=200\n' for i in range(count))

class NativeLaunch(unittest.TestCase):
    def test_ready_belongs_to_exact_native_view(self):
        self.assertTrue(oracle.launch_prerequisites('derp-native ready view=3\n', modules(), 3))
        for serial in ['derp-native ready view=30\n', 'derp-native ready view=3.5\n', 'derp-native ready view=4\n', 'derp-native launch view=3 status=0 producer=1\n']:
            self.assertFalse(oracle.launch_prerequisites(serial, modules(), 3), serial)
        self.assertFalse(oracle.launch_prerequisites('derp-native ready view=1\n', modules(), 1))

    def test_successful_distinct_modules_and_transport_admission(self):
        serial = 'derp-native ready view=3\n'
        for requests in [modules(9), modules(9) + 'DERP GET /assets/module-0.js status=200\n' * 10,
                         modules(9) + 'DERP GET /assets/module-9.js status=404\n']:
            self.assertFalse(oracle.launch_prerequisites(serial, requests, 3))
        self.assertFalse(oracle.launch_prerequisites(serial + 'https start error=Capacity\n', modules(), 3))
        self.assertEqual(len(oracle.module_assets(modules() + modules())), 10)

class NativeReopen(unittest.TestCase):
    def test_completed_close_preserves_app_and_allocates_fresh_view(self):
        opened = 'derp-native launch view=4 status=0 producer=1 app=3 reopen=false\n'
        closed = 'derp-native closed view=4 result=Ok(())\n'
        reopened = 'derp-native launch view=5 status=0 producer=1 app=3 reopen=true\n'
        self.assertEqual(oracle.reopen_identity(opened + closed + reopened, 4), (3, 5))
        for serial in [opened + reopened, opened + reopened + closed,
                       opened + closed + reopened.replace('app=3', 'app=4'),
                       opened + closed + reopened.replace('view=5', 'view=4'),
                       opened + closed + reopened.replace('reopen=true', 'reopen=false'),
                       opened + closed.replace('view=4 ', 'view=40 ') + reopened]:
            self.assertIsNone(oracle.reopen_identity(serial, 4), serial)

class NativeText(unittest.TestCase):
    def test_authenticated_glyph_fixture_matches_and_changed_glyphs_do_not(self):
        glyphs = zlib.decompress((Path(__file__).parent/'fixtures/arm-notes-glyphs.rgb.zlib').read_bytes())
        left, top, right, bottom = oracle.TEXT_REGION
        stride = (right-left)*3
        self.assertEqual(len(glyphs), stride*(bottom-top))
        pixels = bytearray(1024*768*3)
        for row, y in enumerate(range(top,bottom)):
            pixels[(y*1024+left)*3:(y*1024+right)*3] = glyphs[row*stride:(row+1)*stride]
        self.assertTrue(oracle.text_content_rendered(1024,768,pixels))
        pixels[(top*1024+left)*3] ^= 1
        self.assertFalse(oracle.text_content_rendered(1024,768,pixels))

    def test_original_glyph_fixture_keeps_identical_region_in_full_hd(self):
        width,height=1920,1080;left,top,right,bottom=oracle.TEXT_REGION
        data=zlib.decompress((Path(__file__).parent/'fixtures/arm-notes-glyphs.rgb.zlib').read_bytes())
        stride=(right-left)*3;pixels=bytearray(width*height*3)
        for row,y in enumerate(range(top,bottom)):pixels[(y*width+left)*3:(y*width+right)*3]=data[row*stride:(row+1)*stride]
        self.assertTrue(oracle.text_content_rendered(width,height,pixels))
        pixels[(top*width+left)*3]^=1;self.assertFalse(oracle.text_content_rendered(width,height,pixels))

    def test_plain_or_malformed_frames_cannot_prove_document_content(self):
        self.assertFalse(oracle.text_content_rendered(800, 600, bytes(800 * 600 * 3)))
        self.assertFalse(oracle.text_content_rendered(1024, 768, b''))
        for color in (0, 24, 255):
            self.assertFalse(oracle.text_content_rendered(1024, 768, bytes([color]) * (1024 * 768 * 3)))

class ClipboardRenderedListing(unittest.TestCase):
    def test_source_row_is_ready_but_modal_blur_is_not(self):
        left,top,right,bottom=oracle.SOURCE_ICON_REGION
        for name,expected in [('source-folder-icon',True),('source-folder-modal',False)]:
            data=zlib.decompress((Path(__file__).parent/'fixtures'/f'{name}.rgb.zlib').read_bytes())
            stride=(right-left)*3
            self.assertEqual(len(data),stride*(bottom-top))
            pixels=bytearray(1024*768*3)
            for row,y in enumerate(range(top,bottom)):
                pixels[(y*1024+left)*3:(y*1024+right)*3]=data[row*stride:(row+1)*stride]
            self.assertEqual(oracle.source_folder_rendered(1024,768,pixels),expected)
        self.assertFalse(oracle.source_folder_rendered(640,480,bytes(640*480*3)))
        self.assertFalse(oracle.source_folder_rendered(1024,768,b''))

class NativeStreamAdmission(unittest.TestCase):
    def records(self):
        apps = ''.join(f'derp-native launch view={view} status=0 producer=1 app={view-1} reopen=false\n' for view in (3, 4, 5, 6))
        streams = ''.join(f'https-admission cpp={cpp} path=/api/events/stream accepted-before=0\nbrowser-response id={cpp} headers=200 fields=7\n' for cpp in (17, 42, 75, 108))
        source = 'https-admission cpp=124 path=/api/files?virtual_browser=true&dir=Source&offset=0 accepted-before=19\nhttps-admission cpp=124 native=129 accepted-after=20\n'
        return apps, streams, source

    def test_requires_four_open_streams_before_ordinary_admission(self):
        apps, streams, source = self.records()
        evidence = oracle.saturated_stream_queue(apps + streams + source, '')
        self.assertEqual(evidence, {'cpp': 124, 'native': 129, 'before': 19, 'after': 20, 'open_sse': [17, 42, 75, 108], 'app_views': [3, 4, 5, 6]})
        # A similarly numbered response belongs to another request.
        self.assertIsNotNone(oracle.saturated_stream_queue(apps + streams + source + 'browser-response id=1240 headers=200 fields=7\n', ''))
        fourth = streams[streams.index('https-admission cpp=108'):]
        for serial in [apps + streams.replace(fourth, '') + source,
                       apps + streams.replace(fourth, '') + source + fourth,
                       apps + streams + 'browser-response id=108 finish=0\n' + source,
                       apps + streams + source + 'browser-response id=108 finish=0\n',
                       apps.replace('app=5', 'app=4') + streams + source,
                       apps + streams + source + 'derp-native closed view=6 result=Ok(())\n']:
            self.assertIsNone(oracle.saturated_stream_queue(serial, ''), serial)

    def test_completed_rejected_or_unaccepted_work_is_not_slot_starvation(self):
        apps, streams, source = self.records()
        for changed in [source.replace('accepted-after=20', 'accepted-after=19'), source.splitlines()[0] + '\n',
                        source + 'browser-response id=124 headers=200 fields=7\n',
                        source + 'browser-response id=124 finish=1\n']:
            self.assertIsNone(oracle.saturated_stream_queue(apps + streams + changed, ''), changed)
        for status in (200, 404, 500):
            self.assertIsNone(oracle.saturated_stream_queue(apps + streams + source,
                f'DERP GET /api/files?virtual_browser=true&dir=Source&offset=0 status={status}\n'))
        # An unrelated longer path is not the blocked request.
        self.assertIsNotNone(oracle.saturated_stream_queue(apps + streams + source,
            'DERP GET /api/files?virtual_browser=true&dir=Source&offset=00 status=500\n'))

class NativeSharedSources(unittest.TestCase):
    def records(self):
        primary='https-admission cpp=17 path=/api/events/stream accepted-before=0\nhttps-admission cpp=17 native=17 accepted-after=1\nbrowser-response id=17 headers=200 fields=7\n'
        starts='derp-feed delivery view=3 channel=1 epoch=3 kind=0\n'
        app='https-admission cpp=42 path=/api/events/stream accepted-before=1\nhttps-admission cpp=42 native=44 accepted-after=2\nbrowser-response id=44 headers=200 fields=7\n'
        windows=''.join(f'derp-native launch view={v} status=0 producer=1 app={v-1} reopen=false\nderp-native ready view={v}\nderp-feed subscribe view={v} channel={v*2-5} subscription={v*2-4}\n' for v in (3,4,5,6))
        return primary,starts,app,windows,'DERP GET /api/events/stream status=200\n'*2
    def test_primary_stream_is_separate_from_single_app_producer(self):
        primary,start,app,windows,http=self.records()
        self.assertEqual(oracle.shared_feed_sources(primary+start+app+windows,http),{'primary_cpp':17,'app_cpp':42,'producer_view':3,'producer_lease':3,'views':[3,4,5,6]})
    def test_duplicate_fallback_missing_ready_retirement_or_extra_start_reject(self):
        primary,start,app,windows,http=self.records()
        serial=primary+start+app+windows
        for changed,requests in [(start+app+windows,http),(serial+app,http),(serial+start,http),(serial.replace('ready view=6','ready view=60'),http),(serial.replace('app=5','app=4'),http),(serial+'browser-response id=44 finish=0\n',http),(serial+'derp-native closed view=3 result=Ok(())\n',http),(serial+'https start error=Capacity\n',http),(serial,http+'DERP GET /api/events/stream status=200\n')]:
            self.assertIsNone(oracle.shared_feed_sources(changed,requests),changed)

class BodyRegionBounds(unittest.TestCase):
    def test_resize_corner_split_retains_correct_unoccluded_extent(self):
        self.assertEqual(oracle.body_region_bounds([(48,124,720,472),(48,596,708,12)]),(48,124,720,484))
        self.assertEqual(oracle.body_region_bounds([(32,108,960,604)]),(32,108,960,604))
        for regions in ([],[(0,0,0,3)],[(-1,0,5,5)]):
            with self.assertRaises(ValueError):oracle.body_region_bounds(regions)

class NativeFeedHandoff(unittest.TestCase):
    def records(self):
        return ('https-admission cpp=17 native=18 accepted-after=1\nhttps-admission cpp=49 native=51 accepted-after=2\n'
                'derp-native ready view=4\nderp-feed subscribe view=4 channel=4 subscription=5\n'
                'derp-feed delivery view=3 channel=1 epoch=3 kind=0\n'
                'Shell application close view=3 request-status=0\nShell retirement cancel view=3 requests=1 controllers=0\n'
                'browser-response id=51 finish=4\nShell retirement collected view=3\nShell retirement barrier view=3\n'
                'derp-native closed view=3 result=Ok(())\n'
                'derp-feed delivery view=4 channel=4 epoch=10 kind=0\n'
                'https-admission cpp=211 path=/api/events/stream accepted-before=1\nhttps-admission cpp=211 native=223 accepted-after=2\nbrowser-response id=223 headers=200 fields=7\n')
    def test_old_transport_retirement_and_fifo_precede_new_producer(self):
        expected={'view':4,'lease':10,'cpp':211,'native':223,'old_native':51}
        self.assertEqual(oracle.feed_handoff(self.records(),3,3,49,17),expected)
        reversed_completion=self.records().replace('browser-response id=51 finish=4\nShell retirement collected view=3\n','Shell retirement collected view=3\nbrowser-response id=51 finish=4\n')
        self.assertEqual(oracle.feed_handoff(reversed_completion,3,3,49,17),expected)
    def test_missing_or_reordered_proof_cannot_grant_handoff(self):
        serial=self.records();start='derp-feed delivery view=4 channel=4 epoch=10 kind=0\n'
        for changed in [serial.replace('browser-response id=51 finish=4\n',''),serial.replace('id=51 finish=4','id=49 finish=4'),serial.replace(start,'').replace('Shell retirement barrier',start+'Shell retirement barrier'),serial.replace('epoch=10','epoch=3'),serial.replace('browser-response id=51 finish=4\n','').replace('Shell retirement barrier view=3\n','Shell retirement barrier view=3\nbrowser-response id=51 finish=4\n'),serial+'browser-response id=18 finish=4\n',serial.replace('id=223 headers=200','id=223 headers=404'),serial.replace('collected view=3','collected view=30'),serial+'derp-feed delivery view=3 channel=1 epoch=2 kind=2\n']:
            self.assertIsNone(oracle.feed_handoff(changed,3,3,49,17),changed)

    def test_wrong_old_lease_rejects(self):
        serial=self.records()
        self.assertIsNone(oracle.feed_handoff(serial,3,2,49,17))

    def test_extra_stream_during_retirement_rejects(self):
        serial=self.records()
        rogue='https-admission cpp=201 path=/api/events/stream accepted-before=1\n'
        changed=serial.replace('Shell retirement collected view=3',rogue+'Shell retirement collected view=3')
        self.assertIsNone(oracle.feed_handoff(changed,3,3,49,17))

class ClipboardFixture(unittest.TestCase):
    def test_fixture_requires_the_same_three_editable_directories_as_arm(self):
        folders=['Source','CopyTarget','MoveTarget']
        config={'editableFolders':folders,'mediaRoots':[{'namespaced':False,'editableFolders':folders}]}
        self.assertTrue(oracle.clipboard_fixture_writable(config))
        for bad in ({},dict(config,editableFolders=[]),dict(config,editableFolders=['Source','CopyTarget']),dict(config,mediaRoots=[]),dict(config,mediaRoots=[{'namespaced':True,'editableFolders':folders}])):
            self.assertFalse(oracle.clipboard_fixture_writable(bad))

class PrimaryPopulation(unittest.TestCase):
    def test_primary_pixels_are_independent_of_chrome_or_http(self):
        p=bytearray(1024*768*3)
        self.assertFalse(oracle.primary_content_rendered(1024,768,p))
        for x in range(9):
            at=(140*1024+60+x)*3;p[at:at+3]=bytes((x*20,120,60))
        self.assertTrue(oracle.primary_content_rendered(1024,768,p))
        self.assertFalse(oracle.primary_content_rendered(1024,768,b''))
        self.assertFalse(oracle.primary_content_rendered(640,480,p))

class LibraryRows(unittest.TestCase):
    def test_authenticated_populated_and_loading_crops(self):
        import zlib,hashlib
        fixtures=Path(__file__).with_name('fixtures')
        for name,expected,digest in [
            ('library-row-icons.rgb.zlib',True,'0728ce4cef3d6be9740f0cc40ad415fc7ef58af133d8e22a67f489076089c1aa'),
            ('library-loading-icons.rgb.zlib',False,'12fbc6d2e411d08665b880cfbb3c60cdf466dd1ae28bc31c5a7e45892918fae0')]:
            crop=zlib.decompress((fixtures/name).read_bytes())
            self.assertEqual(len(crop),25*314*3);self.assertEqual(hashlib.sha256(crop).hexdigest(),digest)
            pixels=bytearray(1024*768*3)
            for row in range(314):
                offset=((236+row)*1024+64)*3;pixels[offset:offset+75]=crop[row*75:(row+1)*75]
            self.assertEqual(oracle.library_rows_rendered(1024,768,pixels,'DERP GET /api/files?virtual_browser=true&dir=&offset=0 status=200\n'),expected)

    def test_same_finite_app_regions_in_full_hd_scanout(self):
        width,height=1920,1080;pixels=bytearray(width*height*3)
        for y in range(286,292):
            for x in range(70,74):
                at=(y*width+x)*3;pixels[at:at+3]=bytes((22,211,238))
        requests='DERP GET /api/files?virtual_browser=true&dir=&offset=0 status=200\n'
        self.assertTrue(oracle.library_rows_rendered(width,height,pixels,requests))
        self.assertFalse(oracle.library_rows_rendered(width,height,bytes(width*height*3),requests))
        for x in range(9):
            at=(140*width+60+x)*3;pixels[at:at+3]=bytes((x*20,120,60))
        self.assertTrue(oracle.primary_content_rendered(width,height,pixels))
        self.assertFalse(oracle.primary_content_rendered(width,height,b''))

    def test_real_row_marker_and_root_response_are_required(self):
        pixels=bytearray(1024*768*3)
        for y in range(286,292):
            for x in range(70,74):
                p=(y*1024+x)*3;pixels[p:p+3]=bytes((22,211,238))
        requests='DERP GET /api/files?virtual_browser=true&dir=&offset=0 status=200\n'
        self.assertTrue(oracle.library_rows_rendered(1024,768,pixels,requests))
        for response in ('',requests.replace('200','500'),requests.replace('dir=&','dir=Source&')):
            self.assertFalse(oracle.library_rows_rendered(1024,768,pixels,response))
        self.assertFalse(oracle.library_rows_rendered(1024,768,bytes(1024*768*3),requests))
        self.assertFalse(oracle.library_rows_rendered(1024,768,b'',requests))
        self.assertFalse(oracle.library_rows_rendered(640,480,pixels,requests))
        virtual_only=bytearray(1024*768*3)
        for y in range(210,216):
            for x in range(70,74):
                p=(y*1024+x)*3;virtual_only[p:p+3]=bytes((22,211,238))
        self.assertFalse(oracle.library_rows_rendered(1024,768,virtual_only,requests))
        outside=bytearray(1024*768*3)
        for y in range(286,292):
            for x in range(400,404):
                p=(y*1024+x)*3;outside[p:p+3]=bytes((22,211,238))
        self.assertFalse(oracle.library_rows_rendered(1024,768,outside,requests))

if __name__ == '__main__':
    unittest.main()
