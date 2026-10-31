import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from PIL import Image
import glyph_samples as glyph
from trace_samples import parse_trace

INPUT='1@100.000000:qmp_enter_input_send_event {"events":[{"type":"key","data":{"down":true,"key":{"type":"qcode","data":"a"}}}]}'
FLUSH='1@100.007000:virtio_gpu_cmd_res_flush res 0x3, w 32, h 64, x 32, y 96'
MARKER='1@100.110000:virtio_gpu_cmd_res_flush res 0x3, w 32, h 32, x 0, y 32'


class GlyphEvidence(unittest.TestCase):
    def setUp(self):
        self.fixture=glyph.load_fixture();self.blank=Image.new('RGB',(1024,768),'white')
        x,y,w,h=self.fixture['region'];self.after=self.blank.copy()
        self.after.paste(Image.frombytes('RGB',(w,h),self.fixture['pixels']),(x,y))
        self.rows=parse_trace('\n'.join([INPUT,FLUSH,MARKER]))
        self.trial=dict(endpoint=glyph.ENDPOINT,glyph_profile=glyph.PROFILE,kind='key',input_index=0,
            baseline={'capture_trace_begin':0,'capture_trace_end':0},capture_trace_begin=3,capture_trace_end=3)
    def check(self,**changes):
        return glyph.correlate(changes.get('records',self.rows),changes.get('trial',self.trial),
            changes.get('before',self.blank),changes.get('after',self.after),self.fixture)
    def test_semantic_fixture_is_tiny_authenticated_and_caret_free(self):
        self.assertEqual(len(self.fixture['pixels']),630)
        self.assertNotEqual(self.fixture['pixels'],bytes([255])*630)
        self.assertEqual(glyph.patch(self.after,self.fixture),self.fixture['pixels'])
        self.assertEqual(glyph.patch(self.blank,self.fixture),bytes([255])*630)
        self.assertEqual(self.after.getpixel((48,135)),(206,206,206))
        self.assertEqual(self.after.getpixel((48,136)),(164,164,164))
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);(root/'native-first-a.json').write_bytes(glyph.FIXTURE.read_bytes())
            (root/'native-first-a.rgb.zlib').write_bytes(b'changed')
            with self.assertRaises(ValueError):glyph.load_fixture(root/'native-first-a.json')
    def test_unique_whole_glyph_is_separate_from_later_marker(self):
        result=self.check();self.assertTrue(result['accepted'])
        self.assertEqual(result['glyph_proxy_us'],7000)
        self.assertEqual(result['candidate_lines'],[2]);self.assertEqual(result['all_flush_lines'],[2,3])
    def test_whole_field_must_be_empty_then_one_glyph_with_optional_caret(self):
        before=self.blank.copy();after=self.after.copy()
        for y in range(117,145):before.putpixel((34,y),(0,0,0));after.putpixel((49,y),(0,0,0))
        self.assertTrue(self.check(before=before,after=after)['accepted'])
        old_text=self.blank.copy();old_text.putpixel((200,130),(0,0,0))
        self.assertFalse(self.check(before=old_text)['accepted'])
        extra=self.after.copy();extra.putpixel((200,130),(0,0,0))
        self.assertFalse(self.check(after=extra)['accepted'])
        bad_caret=self.blank.copy();bad_caret.putpixel((34,120),(128,128,128))
        self.assertFalse(self.check(before=bad_caret)['accepted'])
    def test_blank_caret_wrong_glyph_and_nonblank_baseline_reject(self):
        caret=self.blank.copy()
        for y in range(120,140):caret.putpixel((40,y),(0,0,0))
        wrong=self.after.copy();wrong.putpixel((35,123),(0,0,0))
        for after in (self.blank,caret,wrong):
            with self.subTest(after=after):self.assertFalse(self.check(after=after)['accepted'])
        self.assertFalse(self.check(before=self.after)['accepted'])
    def test_ambiguous_and_split_publications_are_retained_not_chosen(self):
        for first,second in [(FLUSH,FLUSH.replace('007000','008000')),
                (FLUSH.replace('w 32','w 10'),FLUSH.replace('007000','008000').replace('x 32','x 42'))]:
            rows=parse_trace('\n'.join([INPUT,first,second,MARKER]));trial=dict(self.trial,capture_trace_begin=4,capture_trace_end=4)
            result=self.check(records=rows,trial=trial);self.assertFalse(result['accepted'])
            self.assertEqual(result['candidate_lines'],[2,3]);self.assertEqual(result['all_flush_lines'],[2,3,4])
        rows=parse_trace('\n'.join([INPUT,FLUSH.replace('w 32','w 10'),MARKER]))
        self.assertEqual(self.check(records=rows)['rejection'],'partial glyph publication')
    def test_capture_race_and_stale_blank_baseline_reject(self):
        result=self.check(trial=dict(self.trial,capture_trace_begin=1));self.assertFalse(result['accepted'])
        rows=parse_trace('\n'.join([FLUSH.replace('100.007000','99.999000'),INPUT,FLUSH,MARKER]))
        trial=dict(self.trial,capture_trace_begin=4,capture_trace_end=4)
        self.assertIn('baseline',self.check(records=rows,trial=trial)['rejection'])
    def test_overlapping_release_and_wrong_physical_key_reject(self):
        release=INPUT.replace('100.000000','100.008000').replace('true','false')
        rows=parse_trace('\n'.join([INPUT,FLUSH,release,MARKER]));trial=dict(self.trial,capture_trace_begin=4,capture_trace_end=4)
        self.assertIn('overlapping',self.check(records=rows,trial=trial)['rejection'])
        for replacement in ('"data":"b"','"data":"backspace"'):
            rows=parse_trace('\n'.join([INPUT.replace('"data":"a"',replacement),FLUSH,MARKER]))
            self.assertFalse(self.check(records=rows)['accepted'])
    def test_marker_schema_wrong_profile_and_geometry_do_not_become_glyph_evidence(self):
        for field,value in [('endpoint','QEMU resource_flush marker proxy'),('glyph_profile','x86'),('kind','wheel')]:
            with self.subTest(field=field),self.assertRaises(ValueError):self.check(trial=dict(self.trial,**{field:value}))
        with self.assertRaises(ValueError):self.check(after=self.after.crop((0,0,512,384)))
        trial=copy.deepcopy(self.trial);trial['baseline']['capture_trace_end']=1
        with self.assertRaises(ValueError):self.check(trial=trial)
    def test_all_attempts_required_before_any_percentile(self):
        samples=[dict(accepted=True,glyph_proxy_us=n) for n in range(1,201)]
        report=glyph.summary(samples);self.assertTrue(report['complete'])
        self.assertEqual((report['p50_proxy_us'],report['p99_proxy_us']),(100,198))
        samples[-1]=dict(accepted=False,rejection='ambiguous')
        report=glyph.summary(samples);self.assertFalse(report['complete']);self.assertEqual(report['rejected'],1)
        self.assertNotIn('p50_proxy_us',report);self.assertNotIn('p99_proxy_us',report)
        self.assertFalse(glyph.summary(samples[:-1])['complete'])
    def test_capture_hash_and_cli_keep_incomplete_collection_unqualified(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);self.blank.save(root/'blank.png');self.after.save(root/'after.png')
            def capture(name,begin,end):
                return dict(capture=name,capture_sha256=hashlib.sha256((root/name).read_bytes()).hexdigest(),
                    capture_trace_begin=begin,capture_trace_end=end)
            trial=dict(self.trial,**capture('after.png',3,3));trial['baseline']=capture('blank.png',0,0)
            self.assertEqual(glyph.patch(glyph.decode(root,trial),self.fixture),self.fixture['pixels'])
            with self.assertRaises(ValueError):glyph.decode(root,dict(trial,capture_sha256='0'*64))
            (root/'trace').write_text('\n'.join([INPUT,FLUSH,MARKER]));(root/'trials').write_text(json.dumps(trial)+'\n')
            result=subprocess.run([sys.executable,'-B',str(Path(glyph.__file__)),str(root/'trace'),str(root/'trials'),str(root/'result')],capture_output=True,text=True)
            self.assertEqual(result.returncode,1,result.stderr)
            report=json.loads((root/'result').read_text());self.assertEqual(report['summary']['accepted'],1)
            self.assertFalse(report['summary']['complete']);self.assertNotIn('p50_proxy_us',report['summary'])


if __name__=='__main__':unittest.main()
