"""Pure negative controls. Run on isolated ARM hosts, never the user's desktop."""
import json
import io
import os
import platform
import struct
import wave
import tempfile
from types import SimpleNamespace
from pathlib import Path
import unittest
import zlib
import oracle
import flow

class Evidence(unittest.TestCase):
    def setUp(self):
        self.cases=json.loads((Path(__file__).parent/'fixtures/oracle-cases.json').read_text())
    def test_reject_wrong_window_stale_missing_ack_bad_latest_crash_and_caret(self):
        for changes in self.cases['reject']:
            record=dict(self.cases['base']);record.update(changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                oracle.qualify(record,require_ack=record.pop('require_ack',False))
    def test_normal_run_does_not_invent_ack(self):
        record=dict(self.cases['base'],ack_ns=None)
        result=oracle.qualify(record)
        self.assertFalse(result['ack_available']);self.assertIsNone(result['action_to_ack_observed_upper_ms'])
        self.assertEqual(result['action_to_content_upper_ms'],3)
    def test_latest_invalid_proof_cannot_fall_back_to_old_valid(self):
        frame=(64,64,bytes(range(192))*64)
        value,count=oracle.fingerprint(frame,[(0,0,64,64)])
        good=f'shell-body view=3 source={value:016x} output={value:016x} samples={count} nonuniform=true regions=[(0,0,64,64)]'
        self.assertTrue(oracle.attest(frame,good,3)['available'])
        bad=good.replace('nonuniform=true','nonuniform=false')
        with self.assertRaises(ValueError):oracle.attest(frame,good+'\n'+bad,3)
        with self.assertRaises(ValueError):oracle.attest((64,64,b'x'*12288),good,3)
        self.assertFalse(oracle.attest(frame,good,4)['available'])
    def test_ppm_exact_raster_and_changed_region(self):
        frame=oracle.parse_ppm(b'P6\n2 2\n255\n'+b'abc'*4)
        self.assertEqual(frame[:2],(2,2))
        with self.assertRaises(ValueError):oracle.parse_ppm(b'P6\n2 2\n255\nabc')
        self.assertEqual(oracle.changed_pixels(frame,(2,2,b'xyz'*4),(0,0,2,2)),4)
    def test_focused_chrome_is_measured_without_taskbar_slots(self):
        w,h=400,300;pixels=bytearray(b'\x18\x1c\x26'*(w*h))
        def fill(x,y,rw,rh,color):
            for row in range(y,y+rh):pixels[(row*w+x)*3:(row*w+x+rw)*3]=bytes(color)*rw
        fill(20,60,260,36,(55,122,190));fill(262,238,18,18,(37,59,86))
        bounds=oracle.focused_bounds((w,h,bytes(pixels)))
        self.assertEqual(bounds,(19,59,262,197))
        self.assertEqual(oracle.body_bounds(bounds),(19,95,262,161))
    def test_text_requires_actual_document_glyphs_not_loading_or_caret(self):
        root=Path(__file__).resolve().parents[2]
        glyphs=zlib.decompress((root/'tests/desktop-media/fixtures/arm-notes-glyphs.rgb.zlib').read_bytes())
        width,height=400,400;pixels=bytearray(b'\xff'*(width*height*3));body=(30,50,300,300)
        for row in range(16):pixels[((102+row)*width+42)*3:((102+row)*width+278)*3]=glyphs[row*236*3:(row+1)*236*3]
        self.assertTrue(oracle.text_content((width,height,bytes(pixels)),body))
        self.assertFalse(oracle.text_content((width,height,b'\xff'*(width*height*3)),body))
        frame=(width,height,bytes(pixels))
        self.assertEqual(len(set(oracle.region_bytes(frame,oracle.content(frame,body)))),1)
        instance=flow.Flow.__new__(flow.Flow);instance.target='aarch64';instance.body=lambda view:body
        instance.painted=lambda *args:False
        def opened(path,name,predicate,**options):
            self.assertTrue(predicate(frame,'',4))
            self.assertFalse(predicate((width,height,b'\xff'*(width*height*3)),'',4))
            self.assertEqual(options['affected'],'text')
            self.assertEqual(options['required_request'],'DERP GET /api/files/text?path=arm-notes.txt status=200')
            raise RuntimeError('single line qualified without generic rich-body crop')
        instance.open_file=opened
        with self.assertRaisesRegex(RuntimeError,'single line qualified'):instance.text()
    def test_unrelated_or_control_hit_geometry_cannot_pass_drag(self):
        expected=(100,115,720,520)
        self.assertTrue(oracle.geometry_matches((100,116,720,520),expected))
        self.assertFalse(oracle.geometry_matches((20,60,720,520),expected))
        self.assertFalse(oracle.geometry_matches((100,115,900,520),expected))
    def test_close_of_occluded_window_never_sends_ctrl_w_to_foreground(self):
        instance=flow.Flow.__new__(flow.Flow);instance.windows={3:{'bounds':(20,60,260,180)},4:{'bounds':(20,60,260,180)}}
        instance.order=[3,4];instance.uncertain=set();instance.foreground=4;instance.frame=None
        calls=[];instance.click=lambda *args:calls.append(('click',args));instance.chord=lambda *args:calls.append(('chord',args))
        with self.assertRaisesRegex(ValueError,'occluded'):instance.close(3)
        self.assertEqual(calls,[])
    def test_measured_rows_use_rendered_pitch_instead_of_old48(self):
        width,height=400,300;pixels=bytearray(b'\xff'*(width*height*3));body=(30,50,300,240)
        for center in (100,137,174,211):
            for y in range(center-8,center+9):
                for x in (45,46,59,60):pixels[(y*width+x)*3:(y*width+x)*3+3]=b'\x1e\x64\xe6'
        self.assertEqual(oracle.row_centers((width,height,bytes(pixels)),body),[100,137,174,211])
    def test_actual_44100_wav_prefix_uses_format_not_48000_or_live_header_size(self):
        output=io.BytesIO()
        with wave.open(output,'wb') as sound:
            sound.setnchannels(2);sound.setsampwidth(2);sound.setframerate(44100);sound.writeframes(b'\x01\x00\xff\xff'*441)
        data=bytearray(output.getvalue());struct.pack_into('<I',data,40,0)
        info=oracle.wave_prefix(data)
        self.assertEqual((info['rate'],info['observed_frames'],info['declared_data_bytes']),(44100,441,0))
        self.assertTrue(info['nonzero'])
        with self.assertRaises(ValueError):oracle.wave_prefix(data[:-1])
    def test_admitted_unready_window_is_retained_without_guessing_geometry(self):
        instance=flow.Flow.__new__(flow.Flow);instance.windows={};instance.order=[];instance.retired=set()
        text='derp-native launch view=7 status=0 producer=1 app=6 reopen=false\n'
        instance.observe_admitted(text)
        self.assertTrue(instance.windows[7]['admitted'])
        with self.assertRaisesRegex(ValueError,'unknown geometry'):instance.bounds(7)
        instance.windows.clear();instance.retired.add(7);instance.observe_admitted(text)
        self.assertEqual(instance.windows,{})
    def test_admission_order_preserves_mixed_browser_and_application_chronology(self):
        instance=flow.Flow.__new__(flow.Flow);instance.windows={};instance.order=[];instance.retired=set()
        instance.observe_admitted('shell-created id=1 view=1\nderp-native launch view=3 status=0 producer=1 app=2 reopen=false\nderp-native launch view=4 status=0 producer=1 app=3 reopen=false\n')
        self.assertEqual(instance.order,[1,3,4])
    def test_visible_application_title_fallback_excludes_browser_address(self):
        moved=(128,143,776,561);original=(48,88,720,520)
        point=oracle.focus_point(moved,[original])
        self.assertTrue(768<=point[0]<moved[0]+moved[2]-38)
        self.assertEqual(point[1],161)
        with self.assertRaisesRegex(ValueError,'browser window mark'):oracle.focus_point(moved,[original],browser=True)
    def test_missing_explicit_http_log_fails_before_qmp_connection(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(FileNotFoundError,'HTTP log'):
                flow.Session({'run':directory,'http_log':str(Path(directory)/'missing'),'qmp':'not-connected'})
    def test_prior_action_timing_survives_later_action_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            instance=flow.Flow.__new__(flow.Flow);instance.out=Path(directory)
            instance.frame=(64,128,b'\x00'*(64*128*3));after=(64,128,b'\x09'*(64*128*3))
            instance.s=SimpleNamespace(serial=lambda:'',requests=lambda:'');instance.now=lambda:1000000
            instance.body=lambda view:(0,0,64,128)
            instance.wait=lambda *args:(after,5000000,{'ready':True})
            result=instance.action('drag',3,lambda:None,lambda *args:True)
            self.assertEqual(result['status'],'passed')
            def blocked():raise ValueError('target title occluded')
            with self.assertRaises(ValueError):instance.action('focus',4,blocked,lambda *args:True)
            records=[json.loads(line) for line in (Path(directory)/'actions.jsonl').read_text().splitlines()]
            self.assertEqual([(r['name'],r.get('status')) for r in records if r['phase']=='finished'],[('drag','passed'),('focus','blocked')])
            self.assertEqual(records[1]['capture_ns'],5000000)
    def test_verification_fatal_overrides_cleanup_without_mutating_raw_result(self):
        raw={'stages':[{'stage':'initial-library','status':'passed'},
                       {'stage':'cleanup','status':'passed','result':[{'view':3,'closed':False}]}]}
        self.assertIsNone(oracle.CRASH.search('aligned-frame-allocation error=Allocation(OutOfMemory)'))
        for text in ['VERIFICATION FAILED: slot at /AK/ByteStringImpl.cpp:52','ASSERTION FAILED: condition']:
            derived=oracle.classify_run(raw,text)
            self.assertEqual(derived['overall_verdict'],'guest-failure')
            self.assertEqual(derived['stages'][0]['status'],'passed')
            self.assertEqual(derived['stages'][1]['status'],'blocked')
            self.assertEqual(raw['stages'][1]['status'],'passed')
    def test_browser_address_input_can_split_native_title_blue_bands(self):
        width,height=400,300;pixels=bytearray(b'\x18\x1c\x26'*(width*height*3))
        def fill(x,y,w,h,color):
            for row in range(y,y+h):pixels[(row*width+x)*3:(row*width+x+w)*3]=bytes(color)*w
        fill(20,60,260,36,(55,122,190));fill(55,72,190,12,(15,25,35));fill(262,238,18,18,(37,59,86))
        self.assertEqual(oracle.focused_bounds((width,height,bytes(pixels))),(19,59,262,197))
    @unittest.skipUnless(platform.machine()=='x86_64' and os.environ.get('ALUMINOS_UX_X86_FIXTURE_TESTS')=='1',
                         'x86 fixture controls run explicitly on mind')
    def test_x86_glyph_fixture_requires_its_own_raster_and_rejects_mutation(self):
        directory=Path(__file__).parent/'fixtures';manifest=json.loads((directory/'x86-text-glyphs.json').read_text())
        import hashlib
        compressed=(directory/'x86-text-glyphs.rgb.zlib').read_bytes();glyphs=zlib.decompress(compressed)
        self.assertEqual(hashlib.sha256(compressed).hexdigest(),manifest['fixture_sha256'])
        self.assertEqual(hashlib.sha256(glyphs).hexdigest(),manifest['crop_sha256'])
        self.assertEqual(manifest['known_line'],'Derp ARM acceptance document')
        width,height=400,240;pixels=bytearray(b'\xff'*(width*height*3));body=(30,50,300,180)
        for row in range(16):pixels[((102+row)*width+42)*3:((102+row)*width+278)*3]=glyphs[row*236*3:(row+1)*236*3]
        self.assertTrue(oracle.text_content((width,height,bytes(pixels)),body,'x86_64'))
        self.assertFalse(oracle.text_content((width,height,bytes(pixels)),body,'aarch64'))
        self.assertFalse(oracle.text_content((width,height,bytes(pixels)),(31,50,300,180),'x86_64'))
        pixels[(102*width+42)*3]^=1
        self.assertFalse(oracle.text_content((width,height,bytes(pixels)),body,'x86_64'))
        self.assertFalse(oracle.text_content((width,height,b'\xff'*(width*height*3)),body,'x86_64'))
    def test_subset_preserves_order_initial_cleanup_and_explicit_skips(self):
        self.assertEqual(flow.stage_subset('text,clipboard,browser,google'),('initial','text','clipboard','browser','google','cleanup'))
        with self.assertRaises(ValueError):flow.stage_subset('not-a-stage')
    def test_clipboard_clears_selection_before_destination_without_clearing_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            instance=flow.Flow.__new__(flow.Flow);instance.library=Path(directory)
            (instance.library/'Source').mkdir();(instance.library/'Source/payload.txt').write_bytes(b'payload')
            instance.fresh_explorer=lambda:3;instance.body=lambda view:(0,0,720,484)
            instance.s=SimpleNamespace(requests=lambda:'',serial=lambda:'');state={'selected':[],'clipboard':[],'directory':''}
            def activate(view,path,select=False):
                if select or state['selected']:state['selected']=[path]
                else:state['directory']=path
            def chord(*keys):
                if keys==('ctrl','c'):state['clipboard']=list(state['selected'])
            def key(name):
                if name=='esc':state['selected']=[]
            def wait(*args):
                self.assertEqual(state['directory'],'CopyTarget');self.assertEqual(state['clipboard'],['Source'])
                raise RuntimeError('navigation verified')
            instance.activate_row=activate;instance.chord=chord;instance.key=key;instance.wait=wait
            instance.clipboard_row=lambda view,path,listing,select=False:activate(view,path,select)
            instance.now=lambda:1;instance.row=lambda *args:(100,100)
            def listing(view,label,after,**kwargs):
                if label=='copy-directory':wait()
                return {'centers':[100]}
            instance.clipboard_listing=listing
            with self.assertRaisesRegex(RuntimeError,'navigation verified'):instance.clipboard()
    def test_editor_roi_rejects_single_line_caret_and_toolbar_but_accepts_appended_line(self):
        from collections import Counter
        root=Path(__file__).resolve().parents[2]
        glyphs=zlib.decompress((root/'tests/desktop-media/fixtures/arm-notes-glyphs.rgb.zlib').read_bytes())
        background=Counter(glyphs[i:i+3] for i in range(0,len(glyphs),3)).most_common(1)[0][0]
        width,height=400,400;body=(30,50,300,300);pixels=bytearray(background*(width*height))
        left,top,_,_=oracle.text_region(body)
        for row in range(16):pixels[((top+row)*width+left)*3:((top+row)*width+left+236)*3]=glyphs[row*236*3:(row+1)*236*3]
        before=(width,height,bytes(pixels));region=oracle.editor_text_region(body)
        self.assertTrue(oracle.text_content(before,body))
        self.assertEqual(oracle.changed_pixels(before,before,region),0)
        caret=bytearray(pixels)
        for row in range(top+16,top+32):caret[(row*width+left)*3:(row*width+left)*3+3]=b'\xff\xff\xff'
        self.assertLess(oracle.changed_pixels(before,(width,height,bytes(caret)),region),128)
        toolbar=bytearray(pixels)
        for row in range(body[1],body[1]+40):toolbar[(row*width+body[0])*3:(row*width+body[0]+body[2])*3]=b'\xff'*body[2]*3
        self.assertEqual(oracle.changed_pixels(before,(width,height,bytes(toolbar)),region),0)
        appended=bytearray(pixels)
        # Reuse eight characters of the reviewed real glyph raster on row2;
        # background is identical, so only newly painted glyphs count.
        for row in range(16):appended[((top+16+row)*width+left)*3:((top+16+row)*width+left+64)*3]=glyphs[row*236*3:row*236*3+64*3]
        after=(width,height,bytes(appended))
        self.assertTrue(oracle.text_content(after,body))
        self.assertGreaterEqual(oracle.changed_pixels(before,after,region),128)

if __name__=='__main__':unittest.main()
